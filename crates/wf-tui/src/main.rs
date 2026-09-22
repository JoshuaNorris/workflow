//! Entry point: the terminal, the panic hook, and the sources of messages.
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
use wf_tui::model::tree::TreeBuilder;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{link, run, App, Model, Msg};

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
    let (mut terminal, events) = enter(mouse)?;

    let (tx, mut rx) = mpsc::channel(128);
    let keys = tx.clone();
    std::thread::spawn(move || read_terminal(events, keys));

    // Empty until the daemon's snapshot arrives; the pane says what it is
    // waiting for meanwhile.
    let model = Model::new(
        TreeBuilder::new().build(),
        Theme::from_env(),
        Caps::detect(),
    );
    let outbox = link::spawn(link::address(), tx);
    let mut app = App::new(model).with_outbox(Box::new(outbox));
    let result = run(&mut app, &mut terminal, &mut rx).await;

    let _ = leave(terminal.backend_mut());
    // Dropping the terminal hands the console its original modes back. The
    // sessions are the daemon's and carry on without us.
    drop(terminal);
    result
}

/// Raw mode, the alternate screen, bracketed paste, the mouse when wanted, and
/// a panic hook that undoes them all before the panic message prints.
///
/// Without the hook, a panic in raw mode leaves the shell unusable — and during
/// development you will hit it repeatedly. termina runs it with a fresh handle
/// to the console and restores the console's own modes after it.
fn enter(mouse: bool) -> io::Result<(Terminal<TerminaBackend<PlatformTerminal>>, EventReader)> {
    let mut output = PlatformTerminal::new()?;
    output.enter_raw_mode()?;
    output.set_panic_hook(|handle| {
        let _ = leave(handle);
    });
    let mouse_modes = if mouse { &MOUSE_MODES[..] } else { &[] };
    for mode in MODES.iter().chain(mouse_modes) {
        write!(output, "{}", set(*mode, true))?;
    }
    output.flush()?;

    let events = output.event_reader();
    let terminal = Terminal::new(TerminaBackend::new(output))?;
    Ok((terminal, events))
}

/// Switch off what `enter` switched on, and show the cursor the frames hid.
/// The mouse modes go off whether or not they were on; switching off a mode
/// that is already off costs nothing.
fn leave(out: &mut impl Write) -> io::Result<()> {
    for mode in MODES.iter().chain(&MOUSE_MODES).rev() {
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
