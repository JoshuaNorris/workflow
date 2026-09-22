//! Entry point: the terminal, the panic hook, and the source of messages.
//!
//! One of exactly two files allowed to name `termina` (D1); the other is
//! `input/chord.rs`, which translates its key events. Everything below those two
//! is plain data, which is why the same app runs in `tests/` with no terminal at
//! all — and why moving here from crossterm at M3.4 touched these two files and
//! nothing else.

use std::io::{self, Write};

use ratatui::backend::TerminaBackend;
use ratatui::termina::escape::csi::{Csi, DecPrivateMode, DecPrivateModeCode, Mode};
use ratatui::termina::{Event, EventReader, PlatformTerminal, Terminal as _};
use ratatui::Terminal;
use tokio::sync::mpsc::{self, Sender};

use wf_tui::input::chord;
use wf_tui::model::Pane;
use wf_tui::term::{LocalPty, LocalScreen, Shell};
use wf_tui::theme::{Caps, Theme};
use wf_tui::{run, sample, App, Model, Msg};

/// What the shell is opened at. The first frame measures the real pane and
/// resizes it straight away; this only has to be a size a shell can start in.
const OPENING_SIZE: (u16, u16) = (80, 24);

/// The modes the app switches on, in the order it does. Leaving undoes them in
/// reverse, on the way out and from the panic hook alike.
///
/// Bracketed paste is the reason this library was chosen (X4): termina reads VT
/// input on Windows too, so a terminal that marks a paste has its markers seen
/// and the paste arrives as one `Event::Paste` — no guessing from key timing.
const MODES: [DecPrivateModeCode; 2] = [
    DecPrivateModeCode::ClearAndEnableAlternateScreen,
    DecPrivateModeCode::BracketedPaste,
];

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let (mut terminal, events) = enter()?;

    let (tx, mut rx) = mpsc::channel(128);
    let keys = tx.clone();
    std::thread::spawn(move || read_terminal(events, keys));

    let model = Model::new(sample::tree(), Theme::from_env(), Caps::detect());
    let (cols, rows) = OPENING_SIZE;
    let shell = Shell::detect();
    let mut app = match LocalPty::spawn(&shell, cols, rows, tx) {
        Ok(pty) => {
            let pane = Pane::new(shell.name(), LocalScreen::new(cols, rows));
            App::new(model.with_pane(pane)).with_pane_io(Box::new(pty), OPENING_SIZE)
        }
        // No shell is not a reason to have no tree; the pane says it is empty.
        Err(_) => App::new(model),
    };
    let result = run(&mut app, &mut terminal, &mut rx).await;

    let _ = leave(terminal.backend_mut());
    // Dropping the terminal hands the console its original modes back.
    drop(terminal);
    // The channel first, then the shell: a reader thread blocked handing over
    // output must see the channel close and let go of the PTY, or closing the
    // pseudoconsole waits on it.
    drop(rx);
    drop(app);
    result
}

/// Raw mode, the alternate screen, bracketed paste, and a panic hook that
/// undoes all three before the panic message prints.
///
/// Without the hook, a panic in raw mode leaves the shell unusable — and during
/// development you will hit it repeatedly. termina runs it with a fresh handle
/// to the console and restores the console's own modes after it.
fn enter() -> io::Result<(Terminal<TerminaBackend<PlatformTerminal>>, EventReader)> {
    let mut output = PlatformTerminal::new()?;
    output.enter_raw_mode()?;
    output.set_panic_hook(|handle| {
        let _ = leave(handle);
    });
    for mode in MODES {
        write!(output, "{}", set(mode, true))?;
    }
    output.flush()?;

    let events = output.event_reader();
    let terminal = Terminal::new(TerminaBackend::new(output))?;
    Ok((terminal, events))
}

/// Switch off what `enter` switched on, and show the cursor the frames hid.
fn leave(out: &mut impl Write) -> io::Result<()> {
    for mode in MODES.iter().rev() {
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
