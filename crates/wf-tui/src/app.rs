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

use crate::link::Outbox;
use crate::model::Model;
use crate::msg::{Effect, Msg};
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

pub struct App {
    pub model: Model,
    pacer: Pacer,
    /// Something changed and the screen has not caught up.
    dirty: bool,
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
}

impl App {
    pub fn new(model: Model) -> App {
        App {
            model,
            pacer: Pacer::new(Instant::now()),
            // The first frame has not been drawn.
            dirty: true,
            io: None,
            pending: None,
            resize_due: None,
            stop_daemon: false,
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

    /// One message through `update`, and whatever it asked for.
    ///
    /// Every message dirties the screen, including one that changes nothing: a
    /// redundant frame costs a diff against a buffer that matches, and the pacer
    /// bounds how often even that can happen.
    pub fn handle(&mut self, msg: Msg) -> Vec<Effect> {
        let mut fx = Vec::new();
        update(&mut self.model, msg, &mut fx);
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
                // Back into `update`, which is where the model may change: an
                // action the harness offered opens something to confirm or to
                // type into, exactly as a key would have. An id from a harness
                // we do not have the other end of still falls through silently.
                Effect::Harness(id) => crate::update::harness(&mut self.model, id),
            }
        }
        true
    }
}

/// Runs until something asks to quit or the message source closes.
///
/// Takes the app by reference rather than owning it so a test can look at where
/// it ended up — a loop you cannot inspect after it returns is a loop you can
/// only assert about through the screen.
pub async fn run<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    msgs: &mut Receiver<Msg>,
) -> Result<(), B::Error> {
    loop {
        if app.dirty && app.pacer.try_take(Instant::now()) {
            app.draw(terminal)?;
            continue;
        }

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
            _ = sleep_until(frame_deadline(app)), if app.dirty => {}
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
