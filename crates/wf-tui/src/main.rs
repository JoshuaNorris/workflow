//! Entry point: the terminal, the panic hook, and the event loop.
//!
//! One of exactly two files allowed to name `crossterm` (D1); the other is
//! `input/chord.rs`, which translates its key events. Everything below those two
//! is plain data, which is why the same app runs in `tests/` with no terminal at
//! all — and why a later `termina` evaluation is a spike rather than a rewrite.

use std::io;

use ratatui::crossterm::event::{self, Event};
use ratatui::DefaultTerminal;

use wf_tui::input::chord;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, update, view, Effect, LayoutReport, Model, Msg};

fn main() -> io::Result<()> {
    install_panic_hook();
    let terminal = ratatui::init();
    let result = run(terminal);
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

fn run(mut terminal: DefaultTerminal) -> io::Result<()> {
    let mut model = Model::new(sample::tree(), Theme::from_env(), Caps::detect());
    let mut effects = Vec::new();

    loop {
        let mut report = LayoutReport::default();
        terminal.draw(|frame| view(frame, &model, &mut report))?;

        // Rule 1's other half: the view measured, the model applies. If that
        // moved the viewport, the frame just drawn is stale — redraw before
        // blocking on input rather than showing it until the next keypress.
        if model.apply_layout(&report) {
            continue;
        }

        // Blocking: one source, and nothing animates yet. The next commit turns
        // this into a select over several.
        let msg = match event::read()? {
            Event::Key(key) => match chord::from_event(key) {
                Some(chord) => Msg::Key(chord),
                None => continue,
            },
            Event::Resize(_, _) => Msg::Resize,
            _ => continue,
        };

        effects.clear();
        update(&mut model, msg, &mut effects);
        for effect in &effects {
            match effect {
                Effect::Quit => return Ok(()),
                // M3.4 encodes these and sends them to the agent.
                Effect::PaneKey(_) => {}
            }
        }
    }
}
