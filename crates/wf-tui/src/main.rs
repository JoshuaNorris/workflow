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
use wf_tui::theme::{Caps, Theme};
use wf_tui::{run, sample, App, Model, Msg};

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    install_panic_hook();
    let mut terminal = ratatui::init();

    let (tx, mut rx) = mpsc::channel(128);
    std::thread::spawn(move || read_terminal(tx));

    let mut app = App::new(Model::new(
        sample::tree(),
        Theme::from_env(),
        Caps::detect(),
    ));
    let result = run(&mut app, &mut terminal, &mut rx).await;

    ratatui::restore();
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
