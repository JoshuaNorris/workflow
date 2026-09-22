//! Entry point: the terminal, the panic hook, and the source of messages.
//!
//! One of exactly two files allowed to name `crossterm` (D1); the other is
//! `input/chord.rs`, which translates its key events. Everything below those two
//! is plain data, which is why the same app runs in `tests/` with no terminal at
//! all — and why a later `termina` evaluation is a spike rather than a rewrite.

use std::io;

use ratatui::crossterm::event::{self, Event};
use tokio::sync::mpsc::{self, Sender};

use wf_tui::input::chord;
use wf_tui::model::Pane;
use wf_tui::term::{LocalPty, LocalScreen, Shell};
use wf_tui::theme::{Caps, Theme};
use wf_tui::{run, sample, App, Model, Msg};

/// What the shell is opened at. The first frame measures the real pane and
/// resizes it straight away; this only has to be a size a shell can start in.
const OPENING_SIZE: (u16, u16) = (80, 24);

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    install_panic_hook();
    let mut terminal = ratatui::init();

    let (tx, mut rx) = mpsc::channel(128);
    let keys = tx.clone();
    std::thread::spawn(move || read_terminal(keys));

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

    ratatui::restore();
    // The channel first, then the shell: a reader thread blocked handing over
    // output must see the channel close and let go of the PTY, or closing the
    // pseudoconsole waits on it.
    drop(rx);
    drop(app);
    result
}

/// Restore the terminal before the default hook prints the panic message.
///
/// Without this, a panic in raw mode leaves the shell unusable — and during
/// development you will hit it repeatedly.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ratatui::restore();
        previous(info);
    }));
}

/// Blocking terminal reads, on a thread of their own.
///
/// crossterm's async `EventStream` would remove the thread, but it is a second
/// way to read the same handle and it wants a feature flag on a crate we
/// deliberately reach only through ratatui. A dedicated OS thread that blocks on
/// `read()` and hands finished messages to the runtime is simpler, has the same
/// shape from the loop's side, and ends when the process does.
fn read_terminal(tx: Sender<Msg>) {
    loop {
        let Ok(event) = event::read() else { return };
        let msg = match event {
            Event::Key(key) => match chord::from_event(key) {
                Some(chord) => Msg::Key(chord),
                None => continue,
            },
            Event::Resize(_, _) => Msg::Resize,
            _ => continue,
        };
        // The receiver is gone: the app has quit and this thread is finished.
        if tx.blocking_send(msg).is_err() {
            return;
        }
    }
}
