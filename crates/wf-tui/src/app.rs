//! The loop: messages in, frames out.
//!
//! `select!` over every source, one `update`, drain the effects, draw when the
//! pacer allows it. The keyboard and the daemon both arrive on the one
//! channel; the daemon is what makes the pacer earn its place, because a busy
//! session sends frames with nobody at the keyboard.
//!
//! The file is named `app.rs` rather than the plan's `loop.rs` for the dull
//! reason that `loop` is a keyword and `mod r#loop` is worse than a rename.
//!
//! Nothing here names a terminal type: `run` is generic over the backend, so the
//! tests drive this exact loop through `TestBackend` rather than a copy of it.

use std::time::{Duration, Instant};

use ratatui::backend::Backend;
use ratatui::Terminal;
use tokio::sync::mpsc::Receiver;
use tokio::time::sleep_until;

use wf_core::proto::Request;

use crate::crash::{self, Footing};
use crate::link::Outbox;
use crate::model::Model;
use crate::msg::{Effect, Msg, Repaint};
use crate::pacer::Pacer;
use crate::update::update;
use crate::view::{view, LayoutReport};

/// How long the pane's size must hold still before the daemon is told.
///
/// ConPTY reflows its buffer on every resize, can drop content doing it, and a
/// window drag asks for one per frame (X12). A unix PTY resize is a cheap ioctl,
/// so there it goes straight through. The PTY is the daemon's now, but the
/// platform it runs on is this one.
pub const RESIZE_DEBOUNCE: Duration = if cfg!(windows) {
    Duration::from_millis(100)
} else {
    Duration::ZERO
};

/// Writes the modes the app runs in into the host terminal, as hard as
/// [`Repaint`] says to try.
///
/// A callback rather than something this file does for itself, because the
/// escape sequences that spell those modes belong with the terminal library
/// and that is confined to two files (D1) — neither of them this one. A caller
/// with no host terminal to write to passes [`no_modes`].
pub type HostModes<'a, B> = &'a mut dyn FnMut(&mut B, Repaint) -> Result<(), <B as Backend>::Error>;

/// What puts copied text on the clipboard; see [`App::with_clipboard`].
type Clipboard = Box<dyn FnMut(&str)>;

/// What opens a web address; see [`App::with_browser`].
type Browser = Box<dyn FnMut(&str)>;

/// What writes down another machine's rows; see [`App::with_memory`].
type Memory = Box<dyn FnMut(String, crate::model::world::Remembered)>;

/// What writes down the linked projects; see [`App::with_links`].
type LinksWriter = Box<dyn FnMut(&crate::model::world::Links)>;

pub struct App {
    pub model: Model,
    pacer: Pacer,
    /// Something changed and the screen has not caught up.
    dirty: bool,
    /// The next frame must start from nothing — see [`App::repaint`].
    repaint: Option<Repaint>,
    /// The host's size when the last repaint went out, so a resize message
    /// that turns out not to have changed anything costs nothing.
    repainted_at: Option<(u16, u16)>,
    /// Where requests for the daemon go. `None` with no daemon, as in tests
    /// that only look at the screen.
    io: Option<Box<dyn Outbox>>,
    /// The size the daemon is about to be told, and when. What it was last
    /// told is on the pane, because it is per session.
    pending: Option<(u16, u16)>,
    resize_due: Option<Instant>,
    /// Set by the one command that ends the daemon too. Read after the loop
    /// returns, by whoever has an address to say it to.
    stop_daemon: bool,
    /// What puts text on the clipboard. `None` in tests, which read the
    /// `Copy` effect instead; the binary's knows the platform.
    clipboard: Option<Clipboard>,
    /// What opens a web address. `None` in tests, as above.
    browser: Option<Browser>,
    /// What writes down another machine's rows when they change, so the next
    /// run can list them before the machine answers (M3.26). `None` in tests
    /// that do not ask for it, and then nothing is written anywhere.
    memory: Option<Memory>,
    /// What writes down which projects are copies of one, when a person
    /// changes that (M3.27). `None` in tests, which read the world instead.
    links: Option<LinksWriter>,
}

impl App {
    pub fn new(model: Model) -> App {
        App {
            model,
            pacer: Pacer::new(Instant::now()),
            // The first frame has not been drawn.
            dirty: true,
            repaint: None,
            repainted_at: None,
            io: None,
            pending: None,
            resize_due: None,
            stop_daemon: false,
            clipboard: None,
            browser: None,
            memory: None,
            links: None,
        }
    }

    /// Whether the app left by way of "stop everything", so the daemon is owed
    /// a word before the process goes.
    pub fn asked_to_stop_the_daemon(&self) -> bool {
        self.stop_daemon
    }

    /// Where the daemon's requests go.
    pub fn with_outbox(mut self, io: Box<dyn Outbox>) -> App {
        self.io = Some(io);
        self
    }

    /// What puts copied text on the clipboard.
    pub fn with_clipboard(mut self, clipboard: impl FnMut(&str) + 'static) -> App {
        self.clipboard = Some(Box::new(clipboard));
        self
    }

    /// What opens a web address that was Ctrl+clicked.
    pub fn with_browser(mut self, browser: impl FnMut(&str) + 'static) -> App {
        self.browser = Some(Box::new(browser));
        self
    }

    /// What writes down another machine's rows when they change.
    pub fn with_memory(
        mut self,
        memory: impl FnMut(String, crate::model::world::Remembered) + 'static,
    ) -> App {
        self.memory = Some(Box::new(memory));
        self
    }

    /// What writes down the linked projects when they change.
    pub fn with_links(mut self, write: impl FnMut(&crate::model::world::Links) + 'static) -> App {
        self.links = Some(Box::new(write));
        self
    }

    /// One message through `update`, and whatever it asked for.
    ///
    /// Every message dirties the screen, including one that changes nothing: a
    /// redundant frame costs a diff against a buffer that matches, and the pacer
    /// bounds how often even that can happen.
    pub fn handle(&mut self, msg: Msg) -> Vec<Effect> {
        let mut fx = Vec::new();
        update(&mut self.model, msg, &mut fx);
        if let Some(memory) = &mut self.memory {
            for (name, rows) in self.model.world.take_unsaved() {
                memory(name, rows);
            }
        }
        if self.model.world.take_links_changed() {
            if let Some(write) = &mut self.links {
                write(self.model.world.links());
            }
        }
        self.dirty = true;
        fx
    }

    /// Draw, then apply what the frame measured (Rule 1). Leaves the app dirty
    /// when that moved something, because the frame just drawn is then stale.
    pub fn draw<B: Backend>(&mut self, terminal: &mut Terminal<B>) -> Result<(), B::Error> {
        let mut report = LayoutReport::default();
        let model = &self.model;
        terminal.draw(|frame| view(frame, model, &mut report))?;
        self.dirty = self.model.apply_layout(&report);
        self.schedule_resize(Instant::now());
        Ok(())
    }

    /// Everything a frame usually takes for granted, done again (T12).
    ///
    /// Two things, because a confused host terminal has usually lost both:
    /// the **modes** the app switched on at startup written into it again,
    /// and everything the renderer **remembers** of the last frame thrown
    /// away, so the next draw paints every cell rather than the handful that
    /// changed. How many of the modes go out is [`Repaint`]'s business and the
    /// only thing the two callers differ about.
    ///
    /// Called from one place, for two reasons: the redraw key, which is
    /// somebody saying the screen is wrong, and a resize, which is the host
    /// saying something happened to it.
    ///
    /// This **blanks the host**, so the caller must draw in the same turn: a
    /// wait for a frame token between the two is a wait staring at an empty
    /// screen.
    ///
    /// The modes are written by `modes` — see [`HostModes`] — and not from
    /// here.
    ///
    /// Does nothing unless a repaint was asked for, so the loop can call it
    /// every turn.
    pub fn repaint<B: Backend>(
        &mut self,
        terminal: &mut Terminal<B>,
        modes: HostModes<'_, B>,
    ) -> Result<(), B::Error> {
        let Some(how) = self.repaint.take() else {
            return Ok(());
        };
        let size = terminal.size()?;
        let now = (size.width, size.height);
        // A resize that did not change the size has nothing to put back, and
        // Windows sends a run of them through a window drag. The redraw key
        // never takes this exit: it is somebody saying the screen is wrong at
        // a size nothing has changed.
        if how == Repaint::Routine && self.repainted_at == Some(now) {
            return Ok(());
        }
        self.repainted_at = Some(now);
        modes(terminal.backend_mut(), how)?;
        // Writing to the backend behind the renderer's back leaves what it
        // believes is on screen and what is actually there disagreeing, so
        // what follows has to reset the diff either way.
        //
        // `Terminal::clear` would do it, but it asks the host where its cursor
        // is and *waits for the answer* — and this app is in no position to
        // ask a terminal anything once it is running. The reader thread's
        // blocking read holds the event reader's lock for the whole of its
        // wait, and the query's reply comes back through the same lock, so the
        // ask would block the frame until somebody happened to press a key.
        // (The filter is not the problem: a rejected event is kept, not
        // dropped.) Resizing to the size we are already at clears the screen
        // and resets the diff without asking anything.
        terminal.resize(size.into())?;
        Ok(())
    }

    /// When the daemon is next due to hear the pane's size, if it is owed one.
    pub fn resize_due(&self) -> Option<Instant> {
        self.resize_due
    }

    /// Tell the daemon the pane's size now. The loop calls this when the
    /// debounce runs out; a test may call it to skip the wait.
    pub fn flush_resize(&mut self) {
        self.resize_due = None;
        self.pending = None;
        let (Some(pane), Some(io)) = (&mut self.model.pane, &mut self.io) else {
            return;
        };
        let (cols, rows) = pane.size();
        if pane.told != Some((cols, rows)) {
            io.send(Request::Resize {
                session: pane.session,
                cols,
                rows,
            });
            pane.told = Some((cols, rows));
        }
    }

    /// The screen was resized locally, straight away, by `apply_layout`; the
    /// daemon hears about it once the size has stopped moving. Every *change*
    /// restarts the wait, so a drag sends one resize at the end, not one per
    /// frame — but a frame that merely redraws does not, or a child streaming
    /// output would push its own resize back forever.
    fn schedule_resize(&mut self, now: Instant) {
        let Some(pane) = &self.model.pane else { return };
        if self.io.is_none() || pane.exited.is_some() {
            return;
        }
        let size = Some(pane.size());
        if size == pane.told {
            self.pending = None;
            self.resize_due = None;
        } else if size != self.pending {
            self.pending = size;
            self.resize_due = Some(now + RESIZE_DEBOUNCE);
        }
    }

    /// Carry out what `update` asked for. Returns false when it asked to quit.
    pub fn apply(&mut self, effects: Vec<Effect>) -> bool {
        for effect in effects {
            match effect {
                Effect::Quit => return false,
                Effect::StopDaemon => {
                    self.stop_daemon = true;
                    return false;
                }
                Effect::PaneWrite(data) => {
                    if let (Some(pane), Some(io)) = (&self.model.pane, &mut self.io) {
                        io.send(Request::Input {
                            session: pane.session,
                            data,
                        });
                    }
                }
                Effect::Send(req) => {
                    if let Some(io) = &mut self.io {
                        io.send(req);
                    }
                }
                Effect::SendAll(reqs) => {
                    if let Some(io) = &mut self.io {
                        for req in reqs {
                            io.send(req);
                        }
                    }
                }
                // Recorded rather than done: carrying it out needs the
                // terminal, which the loop has and this does not. The screen
                // is already dirty — every message dirties it and this only
                // ever arrives on one — so the loop's own `dirty` gate is what
                // gets the frame drawn.
                Effect::Repaint(how) => {
                    // Whichever tries harder wins, if both arrive at once.
                    if how == Repaint::Everything || self.repaint.is_none() {
                        self.repaint = Some(how);
                    }
                }
                // Back into `update`, which is where the model may change: an
                // action the harness offered opens something to confirm or to
                // type into, exactly as a key would have. An id from a harness
                // we do not have the other end of still falls through silently.
                Effect::Harness(id) => crate::update::harness(&mut self.model, id),
                Effect::Copy(text) => {
                    if let Some(clipboard) = &mut self.clipboard {
                        clipboard(&text);
                    }
                }
                Effect::OpenLink(url) => {
                    if let Some(browser) = &mut self.browser {
                        browser(&url);
                    }
                }
            }
        }
        true
    }
}

/// For a caller with no host terminal to put back into anything — every test,
/// and the reason [`run`] is handed one of these rather than reaching for the
/// terminal library itself (D1).
pub fn no_modes<B: Backend>(_: &mut B, _: Repaint) -> Result<(), B::Error> {
    Ok(())
}

/// Runs until something asks to quit or the message source closes.
///
/// Takes the app by reference rather than owning it so a test can look at where
/// it ended up — a loop you cannot inspect after it returns is a loop you can
/// only assert about through the screen.
///
/// `modes` is what puts the host terminal back into the modes the app runs in;
/// see [`HostModes`].
///
/// **A panic anywhere else in the process ends this loop** (T21). The hook has
/// already handed the host terminal back to the shell by then, so a frame from
/// here on would be stamped across somebody's prompt; see [`crate::crash`] for
/// why noticing and leaving are two separate moments. The one panic that does
/// not come through there is a panic in the frame itself, which unwinds out of
/// `draw` below and takes this loop with it — it never reaches the check,
/// which is why the two paths cannot interfere.
pub async fn run<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    msgs: &mut Receiver<Msg>,
    modes: HostModes<'_, B>,
) -> Result<(), B::Error> {
    loop {
        let footing = crash::footing();
        match footing {
            // Reported. Nothing left to wait for.
            Footing::Fell => return Ok(()),
            // Being reported. No frames, but no leaving either: the process
            // going now would cut the panic message off mid-print.
            Footing::Falling => {}
            Footing::Standing if app.dirty && app.pacer.try_take(Instant::now()) => {
                // Inside the token, and immediately before the frame: a
                // repaint blanks the host, and any wait between the two is a
                // wait looking at an empty screen.
                app.repaint(terminal, modes)?;
                app.draw(terminal)?;
                continue;
            }
            Footing::Standing => {}
        }

        // A frame is only *waiting* on a token while the app is allowed to
        // draw one. While it is falling over nothing takes a token, so the
        // deadline below is already past and the timer is ready the moment it
        // is polled: the select finishes at once, every turn, and the loop
        // spins at full speed until the panic has finished being printed. It
        // does not starve the runtime outright — tokio's cooperative budget
        // hands the thread back every so often, which is also why no test here
        // can tell the two apart — but it is a core burnt for the length of a
        // stderr write, on the thread that write is happening on.
        let waiting_for_a_frame = app.dirty && footing == Footing::Standing;

        tokio::select! {
            msg = msgs.recv() => {
                // The source is gone: the terminal reader died or the app is
                // being torn down. Either way there is nothing left to react to.
                let Some(msg) = msg else { return Ok(()) };
                let effects = app.handle(msg);
                if !app.apply(effects) {
                    return Ok(());
                }
            }
            // Only armed when there is a frame waiting on a token; otherwise an
            // idle app would wake sixty times a second to draw nothing.
            _ = sleep_until(frame_deadline(app)), if waiting_for_a_frame => {}
            _ = sleep_until(resize_deadline(app)), if app.resize_due.is_some() => {
                app.flush_resize();
            }
        }
    }
}

fn frame_deadline(app: &App) -> tokio::time::Instant {
    tokio::time::Instant::from_std(app.pacer.next_token(Instant::now()))
}

fn resize_deadline(app: &App) -> tokio::time::Instant {
    let due = app.resize_due.unwrap_or_else(Instant::now);
    tokio::time::Instant::from_std(due)
}
