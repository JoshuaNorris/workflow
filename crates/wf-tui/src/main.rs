//! Entry point: the terminal, the panic hook, and the sources of messages.
//!
//! One of exactly two files allowed to name `termina` (D1); the other is
//! `input/chord.rs`, which translates its key events. Everything below those two
//! is plain data, which is why the same app runs in `tests/` with no terminal at
//! all — and why moving here from crossterm at M3.4 touched these two files and
//! nothing else.

use std::io::{self, Write};
use std::time::Duration;

use ratatui::backend::TerminaBackend;
use ratatui::termina::escape::csi::{Csi, DecPrivateMode, DecPrivateModeCode, Mode, Sgr};
use ratatui::termina::escape::osc::{ColorOrQuery, DynamicColorNumber, Osc};
use ratatui::termina::{
    Event, EventReader, PlatformHandle, PlatformTerminal, Terminal as HostTerminal,
};
use ratatui::Terminal;
use tokio::sync::mpsc::{self, Sender};

use wf_tui::crash::{self, Footing};
use wf_tui::input::chord;
use wf_tui::model::tree::TreeBuilder;
use wf_tui::theme::{Caps, Pref, Theme, Variant};
use wf_tui::{link, run, App, Model, Msg, Repaint};

/// The alternate screen, on its own because it is the one mode not restated
/// routinely.
///
/// A terminal is entitled to read a second request to enter it as a fresh
/// save-and-clear rather than as a no-op — xterm does — and the cursor it
/// saves is the one it puts back on the way out. Sending it once per event
/// through a window drag would therefore leave the shell's prompt somewhere
/// odd after a quit, to fix a confusion a resize is no evidence of. The redraw
/// key does send it, because being knocked off the alternate screen is exactly
/// the kind of confusion that key exists for.
const ALT_SCREEN: DecPrivateModeCode = DecPrivateModeCode::ClearAndEnableAlternateScreen;

/// The modes it costs nothing to state again, whatever the terminal. Leaving
/// undoes them in reverse, on the way out and from the panic hook alike.
///
/// Bracketed paste is the reason this library was chosen (X4): termina reads VT
/// input on Windows too, so a terminal that marks a paste has its markers seen
/// and the paste arrives as one `Event::Paste` — no guessing from key timing.
const MODES: [DecPrivateModeCode; 1] = [DecPrivateModeCode::BracketedPaste];

/// The mouse, unless switched off: presses and the wheel (1000, no motion —
/// nothing here follows the pointer), reported in SGR (1006), which has no
/// ceiling on the column the way the legacy encoding does.
///
/// With these on, the terminal's own click-and-drag selection is taken away;
/// Windows Terminal gives it back while Shift is held (X6). That is the cost,
/// and `WORKFLOW_MOUSE=off` is the way to not pay it.
const MOUSE_MODES: [DecPrivateModeCode; 2] = [
    DecPrivateModeCode::MouseTracking,
    DecPrivateModeCode::SGRMouse,
];

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let mouse = std::env::var("WORKFLOW_MOUSE").map_or(true, |v| {
        !matches!(
            v.to_ascii_lowercase().as_str(),
            "off" | "0" | "false" | "no"
        )
    });
    let pref = Pref::from_env();
    let (mut terminal, events, detected) = enter(mouse, pref)?;

    let (tx, mut rx) = mpsc::channel(128);
    // The same channel is how a panic anywhere wakes the loop up to leave
    // (T21) — one door for everything that can interrupt the app.
    crash::wake_with(&tx);
    let keys = tx.clone();
    // Named now, because the name is what the panic message prints and what
    // the app says on the way out: an unnamed thread falling over reads as
    // `thread '<unnamed>' panicked`, which tells nobody anything. Still
    // detached — the handle is dropped and the thread ends with the process.
    let _reading = std::thread::Builder::new()
        .name("reading the terminal".into())
        .spawn(move || read_terminal(events, keys))?;

    let caps = Caps::detect();
    // Empty until the daemon's snapshot arrives; the pane says what it is
    // waiting for meanwhile.
    let model = Model::new(
        TreeBuilder::new().build(),
        Theme::resolve(pref, detected, caps),
        caps,
    );
    let address = link::address();
    let outbox = link::spawn(address.clone(), tx);
    let mut app = App::new(model).with_outbox(Box::new(outbox));
    // The loop's way of putting the host terminal back the way the app needs
    // it, for the redraw key and for a resize (T12). It is a callback because
    // these sequences belong here, with the terminal library (D1).
    let mut modes = |out: &mut TerminaBackend<PlatformTerminal>, how| assert_modes(out, mouse, how);
    let result = run(&mut app, &mut terminal, &mut rx, &mut modes).await;

    let _ = leave(terminal.backend_mut());
    // Dropping the terminal hands the console its original modes back. The
    // sessions are the daemon's and carry on without us — unless this is the
    // one way out that takes them with it, which is said here rather than
    // through the link task, because that task is not guaranteed another turn
    // before the process goes.
    drop(terminal);
    if app.asked_to_stop_the_daemon() {
        let _ = link::shutdown(&address).await;
    }
    if crash::footing() != Footing::Standing {
        eprintln!("{}", fell_over(crash::who().and_then(|who| who.name())));
        std::process::exit(1);
    }
    result
}

/// What the app adds to a panic that has already been printed (T21).
///
/// Not the panic itself: the hook this sits behind has put that on stderr
/// already, and a second copy would only make the first harder to find. What is
/// missing from it is which of the app's threads went, and — the thing nothing
/// else says — that the app is gone rather than sitting there wedged.
///
/// A panic in the link or in the launcher reads as `main`, because the runtime
/// is a current-thread one and those are tasks rather than threads of their own.
/// That is the truth about where it happened, and the panic message above says
/// the same.
fn fell_over(who: Option<&str>) -> String {
    let who = who.unwrap_or("a thread with no name");
    format!(
        "workflow: '{who}' fell over — the reason is above. \
         Your terminal has been put back the way it was found and the app has \
         quit; it is gone, not stuck."
    )
}

/// How long the terminal gets to answer the background question.
///
/// Short on purpose. Most terminals answer in under a millisecond; the ones
/// that do not answer at all — conhost, a pipe, an editor's built-in terminal
/// — never will, and every millisecond spent finding that out is a millisecond
/// before the first frame. Nothing is lost by giving up: the answer would only
/// have chosen a palette, and there is a good default and an override.
const BACKGROUND_TIMEOUT: Duration = Duration::from_millis(120);

/// Ask the terminal what colour its background is, and work out which palette
/// suits it.
///
/// `COLORFGBG` first, because it is already in the environment and costs
/// nothing. Otherwise OSC 11, which is the one question in this app that
/// *waits* for the terminal — hence the timeout, and hence being done here,
/// once, before the loop exists.
///
/// This is the only place the app ever *asks* the terminal anything, and it
/// has to happen before the reader thread starts — not because the reply would
/// be lost to that thread's filter, which keeps a rejected event rather than
/// dropping it, but because of the lock behind it. A blocking read holds the
/// event reader's lock for the whole of its wait, and a reply comes back
/// through the same lock, so once that thread is running the answer to any
/// question would arrive no sooner than the next keypress.
fn background(out: &mut PlatformTerminal) -> Option<Variant> {
    if let Some(variant) = std::env::var("COLORFGBG")
        .ok()
        .as_deref()
        .and_then(Variant::from_colorfgbg)
    {
        return Some(variant);
    }

    let query = Osc::ChangeDynamicColors(
        DynamicColorNumber::TextBackgroundColor,
        vec![ColorOrQuery::Query],
    );
    // A terminal that cannot be written to has bigger problems than its
    // palette, and the next thing that writes will report them.
    write!(out, "{query}").ok()?;
    out.flush().ok()?;

    let is_background = |event: &Event| {
        matches!(
            event,
            Event::Osc(Osc::ChangeDynamicColors(
                DynamicColorNumber::TextBackgroundColor,
                _
            ))
        )
    };
    if !out.poll(is_background, Some(BACKGROUND_TIMEOUT)).ok()? {
        return None;
    }
    let Ok(Event::Osc(Osc::ChangeDynamicColors(_, colors))) = out.read(is_background) else {
        return None;
    };
    // A terminal answering its own query with `?` would be nonsense, but it is
    // a shape the type allows, so it is a `None` rather than a panic.
    match colors.first() {
        Some(ColorOrQuery::Color(c)) => Some(Variant::from_background(c.red, c.green, c.blue)),
        _ => None,
    }
}

/// Raw mode, the alternate screen, bracketed paste, the mouse when wanted, and
/// a panic hook that undoes them all before the panic message prints.
///
/// Without the hook, a panic in raw mode leaves the shell unusable — and during
/// development you will hit it repeatedly. termina runs it with a fresh handle
/// to the console and restores the console's own modes after it.
///
/// The background question is asked here and only here, because here is the
/// one moment it can be: raw mode is on, so the reply will not be echoed or
/// line-buffered, and the reader thread has not started, so nothing is holding
/// the lock the answer has to come back through. It is skipped entirely unless
/// the answer could change anything — an explicit `dark` or `light` costs no
/// round trip.
fn enter(
    mouse: bool,
    pref: Pref,
) -> io::Result<(
    Terminal<TerminaBackend<PlatformTerminal>>,
    EventReader,
    Option<Variant>,
)> {
    let mut output = PlatformTerminal::new()?;
    arm(&mut output, mouse)?;
    tell_the_app_it_fell();

    let detected = match pref {
        Pref::Auto => background(&mut output),
        _ => None,
    };

    let events = output.event_reader();
    let terminal = Terminal::new(TerminaBackend::new(output))?;
    Ok((terminal, events, detected))
}

/// Everything done to a terminal on the way in: raw mode, the panic hook, and
/// the modes — in that order, so the first thing that can go wrong already has
/// somewhere to land.
///
/// Generic over the terminal so the panic test can watch it arm one that
/// records rather than a console (T14). `set_panic_hook` is why it has to be:
/// it wants a real console handle to give the hook, and there is no making one
/// in a test.
fn arm<T: HostTerminal>(out: &mut T, mouse: bool) -> io::Result<()> {
    out.enter_raw_mode()?;
    // Spelled as a plain function pointer rather than handed straight over,
    // because `set_panic_hook` is generic and a function *item* is a type of
    // its own: named like this, what it receives is a `fn` the test can
    // compare, which is what turns "a hook was installed" into "the hook that
    // puts the terminal back was installed" (T14). A hook that only sometimes
    // restores would be a closure and would not fit here at all.
    let hook: fn(&mut PlatformHandle) = restore;
    out.set_panic_hook(hook);
    assert_modes(out, mouse, Repaint::Everything)
}

/// Every mode the app runs in, written into a terminal. Called on the way in,
/// and again whenever the host may have been put back to its own defaults by
/// something outside the app — the redraw key, and a resize (T12).
///
/// `how` decides whether the alternate screen is among them; see
/// [`ALT_SCREEN`] for why a resize leaves that one alone. Everything else here
/// costs a handful of bytes and no terminal minds hearing it twice, which is
/// what makes re-asserting them on a resize worth doing at all.
///
/// **The pen goes first**, because whoever asked for this clears the screen
/// straight after and an erase paints every cell with the *current* background
/// — so a stale one left behind by something outside the app would survive the
/// very repaint meant to get rid of it, and the next frame's diff would skip
/// those cells because a blank cell is what it expects to find there.
///
/// Raw mode is not here. It is a console-driver setting rather than an escape
/// sequence, it is undone by leaving the process, and nothing a child does can
/// reach it: the app never passes a child's bytes through to the host (L1 D3).
fn assert_modes(out: &mut impl Write, mouse: bool, how: Repaint) -> io::Result<()> {
    write!(out, "{}", Csi::Sgr(Sgr::Reset))?;
    let alt: &[DecPrivateModeCode] = match how {
        Repaint::Everything => &[ALT_SCREEN],
        Repaint::Routine => &[],
    };
    let mouse_modes = if mouse { &MOUSE_MODES[..] } else { &[] };
    for mode in alt.iter().chain(&MODES).chain(mouse_modes) {
        write!(out, "{}", set(*mode, true))?;
    }
    // A frame hides and shows the cursor as it pleases, so this is only ever
    // undone a moment later — but a host that has been reset may have it
    // hidden with nothing on the way to show it again.
    write!(out, "{}", set(DecPrivateModeCode::ShowCursor, true))?;
    out.flush()
}

/// What the panic hook does: stop the app drawing, then put the terminal back
/// before the message prints.
///
/// A named function rather than a closure inside `enter` so the panic test can
/// drive the same code the hook runs (T14).
///
/// **The order is the whole of T21.** From the first byte below, the screen in
/// front of the person is their shell again, so a frame decided on after it is
/// a frame stamped over their prompt. Saying so first costs one atomic store
/// and closes that window; see [`crash::falling`] for why it may not cost any
/// more than that.
fn restore(out: &mut impl Write) {
    crash::falling();
    let _ = leave(out);
}

/// Chain a hook *behind* whatever is installed, to tell the app it may go once
/// the panic has been reported (T21).
///
/// The other end of [`restore`], and separate from it on purpose. `restore`
/// runs first and stops the drawing; this runs after the whole chain below it,
/// which includes the hook that prints the panic message — so by the time the
/// loop is sent home there is nothing left to cut off. Folding the two together
/// would mean choosing between a frame on the shell and a half-printed reason.
///
/// Not part of [`arm`], because arming is about a terminal and this is about
/// the app: `arm` is called against a recorder in the tests, and a test that
/// quietly installs a process-wide hook and leaves it there is a test that
/// changes how every test after it panics.
fn tell_the_app_it_fell() {
    let printed = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        printed(info);
        crash::fell();
    }));
}

/// Switch off what `enter` switched on, and show the cursor the frames hid.
/// The mouse modes go off whether or not they were on; switching off a mode
/// that is already off costs nothing.
fn leave(out: &mut impl Write) -> io::Result<()> {
    let on = [ALT_SCREEN];
    for mode in on.iter().chain(&MODES).chain(&MOUSE_MODES).rev() {
        write!(out, "{}", set(*mode, false))?;
    }
    write!(out, "{}", set(DecPrivateModeCode::ShowCursor, true))?;
    out.flush()
}

fn set(mode: DecPrivateModeCode, on: bool) -> Csi {
    let mode = DecPrivateMode::Code(mode);
    Csi::Mode(if on {
        Mode::SetDecPrivateMode(mode)
    } else {
        Mode::ResetDecPrivateMode(mode)
    })
}

/// Blocking terminal reads, on a thread of their own.
///
/// termina's reader is a cloneable handle onto the console's input, made to be
/// read from wherever is convenient. A dedicated OS thread that blocks on it and
/// hands finished messages to the runtime keeps the loop a plain `select!` over
/// one channel, and ends when the process does.
///
/// The filter keeps back what is not input — replies to queries the app never
/// makes — so they neither wake the loop nor get mistaken for keys.
fn read_terminal(events: EventReader, tx: Sender<Msg>) {
    loop {
        let Ok(event) = events.read(|e| !e.is_escape()) else {
            return;
        };
        let msg = match event {
            Event::Key(key) => match chord::from_event(key) {
                Some(chord) => Msg::Key(chord),
                None => continue,
            },
            Event::Mouse(mouse) => match chord::from_mouse(mouse) {
                Some(mouse) => Msg::Mouse(mouse),
                None => continue,
            },
            Event::Paste(text) => Msg::Paste(text),
            Event::WindowResized(_) => Msg::Resize,
            _ => continue,
        };
        // The receiver is gone: the app has quit and this thread is finished.
        if tx.blocking_send(msg).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    //! The panic path (T14).
    //!
    //! M3.0 installed a hook that puts the terminal back and nothing has ever
    //! made it fire. What is proven here is deliberately narrow, because
    //! drawing is the safest place in this app to fall over — the view holds
    //! `&Model` and cannot change anything (Rule 1), so a panic in a frame
    //! leaves no half-written state behind it. What is left to prove is that
    //! the panic gets out of the frame at all, that the process hook runs when
    //! it does, and that what the hook writes is what actually puts a terminal
    //! back.
    //!
    //! `set_panic_hook` wants a real console handle to give the hook, so the
    //! two halves are checked separately: that the hook is installed, against
    //! a terminal that records rather than a console, and that the thing
    //! installed restores, by running it as the process hook over a real
    //! panic.
    //!
    //! **The worse case is here now** *(T21)*. A panic on a *background*
    //! thread — the reader thread, the link task — runs the same hook, tidies
    //! the terminal up, and used to leave the app drawing into a terminal that
    //! had been put away. [`a_panic_on_another_thread_stops_the_loop`] drives
    //! the real loop over a backend that counts frames and says which of them
    //! landed after the fall, so "nothing is drawn afterwards" is a number
    //! rather than a hope.
    //!
    //! The two cases do not touch. A panic in the frame unwinds out of `run`
    //! and never reaches the check that stops the loop; a panic anywhere else
    //! is caught by nothing and only the check ends it.

    use std::panic::{self, AssertUnwindSafe};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use ratatui::backend::{Backend, ClearType, TestBackend};
    use ratatui::buffer::Cell;
    use ratatui::layout::{Position, Size};
    use ratatui::termina::{PlatformHandle, WindowSize};
    use wf_tui::{no_modes, sample};

    use super::*;

    /// Somewhere to write that is not a console.
    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Sink {
        fn text(&self) -> String {
            let held = self.0.lock().expect("the sink");
            String::from_utf8(held.clone()).expect("escape sequences are ASCII")
        }
    }

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().expect("the sink").extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// Hold the panic path, which is process-wide twice over: one hook, and one
    /// [`crash`] state that the whole binary shares. Tests run in parallel, so
    /// every test that touches either takes this first and starts on its feet.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let held = ONE_AT_A_TIME
            .lock()
            .unwrap_or_else(|held| held.into_inner());
        crash::forget();
        held
    }

    /// Run `body` with the app's own panic path installed — [`restore`]
    /// writing into a sink instead of a console, and
    /// [`tell_the_app_it_fell`] chained behind it — and hand back what the
    /// hook wrote.
    ///
    /// The hook is process-wide, so one test holds it at a time; a panic
    /// anywhere else while it is held would be swallowed rather than printed.
    ///
    /// The whole chain rather than half of it, because what the app does about
    /// a panic is spread across the two halves and a test of one half only
    /// would be a test of a thing the app never runs.
    fn panicked(body: impl FnOnce()) -> String {
        let _held = alone();

        let sink = Sink::default();
        let hook_sink = sink.clone();
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |_| restore(&mut hook_sink.clone())));
        tell_the_app_it_fell();
        body();
        panic::set_hook(previous);
        sink.text()
    }

    #[test]
    fn a_panic_mid_frame_puts_the_terminal_back() {
        let mut terminal = Terminal::new(TestBackend::new(20, 5)).expect("a terminal to draw on");
        let written = panicked(|| {
            let fell_over = panic::catch_unwind(AssertUnwindSafe(|| {
                // The draw closure is the app's own code running with a frame
                // half written — the place M3.0's hook was installed for.
                terminal.draw(|_frame| panic!("a widget fell over")).ok();
            }));
            assert!(fell_over.is_err(), "the frame did actually panic");
        });

        // The bytes, not a second call to `leave`: comparing the hook's output
        // with `leave`'s own would pass just as happily if `leave` stopped
        // switching one of these off.
        for (sequence, what) in [
            ("\x1b[?1049l", "the alternate screen is left"),
            ("\x1b[?2004l", "bracketed paste is switched off"),
            ("\x1b[?1000l", "mouse reporting is switched off"),
            ("\x1b[?1006l", "and its encoding with it"),
            ("\x1b[?25h", "and the cursor the frames hid comes back"),
        ] {
            assert!(
                written.contains(sequence),
                "{what}: the hook wrote {written:?}"
            );
        }
    }

    #[test]
    fn nothing_is_written_when_nothing_panics() {
        // Otherwise the test above would pass against a hook that never ran,
        // on bytes something else had left in the sink.
        assert_eq!(panicked(|| {}), "");
    }

    /// Somewhere to write that remembers how the app was doing when the first
    /// byte reached it.
    struct Watching(Option<Footing>);

    impl Write for Watching {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.get_or_insert_with(crash::footing);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_app_stops_drawing_before_the_terminal_starts_going_back() {
        let _held = alone();
        let mut watching = Watching(None);
        restore(&mut watching);
        assert_eq!(
            watching.0,
            Some(Footing::Falling),
            "from the first byte of the leaving sequence the screen in front of \
             the person is their shell again, so the app has to have been told \
             to stop drawing before it — not after, and not by somebody else \
             later"
        );
    }

    /// A backend that draws nothing and counts being asked to.
    ///
    /// Nothing here needs a screen. The only question T21 asks is *whether* a
    /// frame was drawn, and above all whether one was drawn after the terminal
    /// had already been handed back to the shell — which is a count, not a
    /// picture.
    struct Watched {
        frames: Arc<AtomicUsize>,
        /// Frames asked for once the app had fallen over. Every one of these
        /// is a frame stamped across somebody's prompt.
        on_the_shell: Arc<AtomicUsize>,
    }

    impl Backend for Watched {
        type Error = std::convert::Infallible;

        fn draw<'a, I>(&mut self, _content: I) -> Result<(), Self::Error>
        where
            I: Iterator<Item = (u16, u16, &'a Cell)>,
        {
            if crash::footing() != Footing::Standing {
                self.on_the_shell.fetch_add(1, Ordering::Relaxed);
            }
            self.frames.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn hide_cursor(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }

        fn show_cursor(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }

        fn get_cursor_position(&mut self) -> Result<Position, Self::Error> {
            Ok(Position::ORIGIN)
        }

        fn set_cursor_position<P: Into<Position>>(&mut self, _: P) -> Result<(), Self::Error> {
            Ok(())
        }

        fn clear(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }

        fn clear_region(&mut self, _: ClearType) -> Result<(), Self::Error> {
            Ok(())
        }

        fn size(&self) -> Result<Size, Self::Error> {
            Ok(Size::new(90, 24))
        }

        fn window_size(&mut self) -> Result<ratatui::backend::WindowSize, Self::Error> {
            Ok(ratatui::backend::WindowSize {
                columns_rows: Size::new(90, 24),
                pixels: Size::new(0, 0),
            })
        }

        fn flush(&mut self) -> Result<(), Self::Error> {
            Ok(())
        }
    }

    /// How long the loop gets to notice. Generous: it should take microseconds,
    /// and the only thing the number decides is how long a broken version takes
    /// to be called broken.
    const PATIENCE: Duration = Duration::from_secs(20);

    #[test]
    fn a_panic_on_another_thread_stops_the_loop() {
        let frames = Arc::new(AtomicUsize::new(0));
        let on_the_shell = Arc::new(AtomicUsize::new(0));
        let stopped = Arc::new(AtomicUsize::new(0));

        // Nothing is asserted inside the body: the hook held while it runs
        // writes into a sink instead of printing, so a panic in there — which
        // is what a failed assertion is — would come out as a test that failed
        // and said nothing about why.
        let counted = Arc::clone(&frames);
        let stamped = Arc::clone(&on_the_shell);
        let ended = Arc::clone(&stopped);
        let written = panicked(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a runtime");
            runtime.block_on(async move {
                let mut terminal = Terminal::new(Watched {
                    frames: Arc::clone(&counted),
                    on_the_shell: stamped,
                })
                .expect("a backend that cannot fail");
                let (tx, mut rx) = mpsc::channel(16);
                crash::wake_with(&tx);
                let mut app = App::new(Model::new(sample::tree(), Theme::DARK, Caps::ASCII));

                let drawn = Arc::clone(&counted);
                std::thread::Builder::new()
                    .name("the link".into())
                    .spawn(move || {
                        // Wait for the app to draw and then go quiet. The
                        // frame this test is about is one the loop *decides
                        // on* after the fall; one already half built when the
                        // panic landed would be nobody's fault and would only
                        // make this flake.
                        loop {
                            let seen = drawn.load(Ordering::Relaxed);
                            std::thread::sleep(Duration::from_millis(20));
                            if seen > 0 && drawn.load(Ordering::Relaxed) == seen {
                                break;
                            }
                        }
                        panic!("the daemon said something impossible");
                    })
                    .expect("a thread to fall over");

                // With nowhere for the app to notice this, the loop runs for
                // ever — so a timeout rather than a bare await, because a test
                // that hangs says nothing either.
                let left = tokio::time::timeout(
                    PATIENCE,
                    run(&mut app, &mut terminal, &mut rx, &mut no_modes),
                )
                .await;
                ended.store(usize::from(left.is_ok()), Ordering::Relaxed);
                // Held until here on purpose: a loop that stopped because its
                // last sender went away would pass without noticing anything.
                drop(tx);
            });
        });

        assert_eq!(
            stopped.load(Ordering::Relaxed),
            1,
            "the loop has to stop when a thread under it falls over, and it had \
             {:?} to do it in",
            PATIENCE
        );
        assert!(
            frames.load(Ordering::Relaxed) > 0,
            "the app drew while it was standing, or the count below proves nothing"
        );
        assert_eq!(
            on_the_shell.load(Ordering::Relaxed),
            0,
            "nothing may be drawn once the hook has handed the terminal back: \
             those frames land on the person's own shell"
        );
        // And the hook still did its own job on the way past.
        assert!(
            written.contains("\x1b[?1049l"),
            "the alternate screen is still left: {written:?}"
        );
    }

    #[test]
    fn what_the_app_says_on_the_way_out_names_the_thread() {
        // The panic message above it says where; this says who and that the
        // app is gone. A version that dropped the name would leave a person
        // with "something fell over" and nothing to act on.
        let said = fell_over(Some("reading the terminal"));
        assert!(said.contains("reading the terminal"), "{said}");
        assert!(said.contains("quit"), "and that the app is gone: {said}");
    }

    /// A terminal that records what was done to it rather than doing it.
    #[derive(Default)]
    struct Recorder {
        written: Vec<u8>,
        raw: bool,
        /// The hook that was installed, by identity — not merely that one was.
        hook: Option<fn(&mut PlatformHandle)>,
        /// Whether a hook was in place by the time the first byte went out.
        armed_first: bool,
    }

    impl Write for Recorder {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written.is_empty() {
                self.armed_first = self.hook.is_some();
            }
            self.written.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    // Only what `arm` reaches for is answered. The rest cannot be faked —
    // `EventReader` is a handle on a real console's input — and is never
    // called, so saying so loudly is better than inventing one.
    impl HostTerminal for Recorder {
        fn enter_raw_mode(&mut self) -> io::Result<()> {
            self.raw = true;
            Ok(())
        }

        fn enter_cooked_mode(&mut self) -> io::Result<()> {
            Ok(())
        }

        fn get_dimensions(&self) -> io::Result<WindowSize> {
            unimplemented!("a recorder has no size")
        }

        fn event_reader(&self) -> EventReader {
            unimplemented!("a recorder has no input")
        }

        fn poll<F: Fn(&Event) -> bool>(&self, _: F, _: Option<Duration>) -> io::Result<bool> {
            unimplemented!("a recorder has no input")
        }

        fn read<F: Fn(&Event) -> bool>(&self, _: F) -> io::Result<Event> {
            unimplemented!("a recorder has no input")
        }

        fn set_panic_hook(&mut self, f: impl Fn(&mut PlatformHandle) + Send + Sync + 'static) {
            // `arm` takes a plain function pointer, so this is one, and which
            // one can be checked. A closure that only *sometimes* restores
            // would fail the downcast and leave this `None`.
            let any: &dyn std::any::Any = &f;
            self.hook = any.downcast_ref::<fn(&mut PlatformHandle)>().copied();
        }
    }

    #[test]
    fn a_terminal_is_never_armed_without_the_hook_that_disarms_it() {
        let mut recorder = Recorder::default();
        arm(&mut recorder, true).expect("a recorder cannot fail");
        assert!(recorder.raw, "raw mode is entered");
        // By address, which is as close to identity as function pointers get —
        // two functions with the same body may be merged into one, but a hook
        // that restores and a hook that does not never will be.
        let installed = restore as fn(&mut PlatformHandle);
        assert!(
            recorder
                .hook
                .is_some_and(|hook| std::ptr::fn_addr_eq(hook, installed)),
            "and the hook installed is the one that puts the terminal back — \
             not merely some hook, which any do-nothing would satisfy"
        );
        assert!(
            recorder.armed_first,
            "before the first mode goes out, or the window between them is one \
             where a panic strands the shell"
        );
    }

    fn written(mouse: bool, how: Repaint) -> String {
        let mut out = Vec::new();
        assert_modes(&mut out, mouse, how).expect("a vector cannot fail");
        String::from_utf8(out).expect("ASCII")
    }

    #[test]
    fn what_is_switched_on_is_what_is_switched_off() {
        let on = written(true, Repaint::Everything);
        let mut off = Vec::new();
        leave(&mut off).expect("a vector cannot fail");
        let off = String::from_utf8(off).expect("ASCII");

        for code in ["1049", "2004", "1000", "1006"] {
            assert!(on.contains(&format!("\x1b[?{code}h")), "{code} goes on");
            assert!(off.contains(&format!("\x1b[?{code}l")), "{code} goes off");
        }
        assert!(off.contains("\x1b[?25h"), "and the cursor comes back");
    }

    #[test]
    fn the_pen_is_reset_before_anything_that_paints_with_it() {
        // Whoever calls this clears the screen next, and an erase uses the
        // current background, so a stale one would survive the repaint meant
        // to remove it. `ESC [ m` is `ESC [ 0 m`: an omitted SGR parameter is
        // zero, and that is the spelling termina writes.
        let on = written(true, Repaint::Everything);
        assert!(on.starts_with("\x1b[m"), "{on:?}");
    }

    #[test]
    fn a_resize_does_not_ask_to_enter_the_alternate_screen_again() {
        // A terminal may take a second request as a fresh save-and-clear, and
        // a window drag would be one of those per event.
        let routine = written(true, Repaint::Routine);
        assert!(!routine.contains("1049"), "{routine:?}");
        for still in ["\x1b[?2004h", "\x1b[?1000h", "\x1b[?1006h", "\x1b[?25h"] {
            assert!(routine.contains(still), "{still:?} still goes out");
        }
    }

    #[test]
    fn a_terminal_asked_for_no_mouse_is_not_given_one() {
        let on = written(false, Repaint::Everything);
        assert!(on.contains("\x1b[?1049h"), "the screen still swaps");
        assert!(
            !on.contains("1000") && !on.contains("1006"),
            "WORKFLOW_MOUSE=off leaves the terminal's own selection alone: {on:?}"
        );
    }
}
