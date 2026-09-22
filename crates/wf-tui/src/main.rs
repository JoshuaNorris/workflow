//! Entry point: the terminal, the panic hook, and the event loop.
//!
//! `crossterm` is named here and nowhere else in the crate (D1) — the adapter
//! rule that keeps a later `termina` evaluation a spike rather than a rewrite.
//! Everything below the key translation is plain data, which is why the same app
//! runs in `tests/` with no terminal at all.

use std::io;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::DefaultTerminal;

use wf_tui::theme::{Caps, Theme};
use wf_tui::{handle_key, sample, view, Key, LayoutReport, Model};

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

    loop {
        let mut report = LayoutReport::default();
        terminal.draw(|frame| view(frame, &model, &mut report))?;

        // Rule 1's other half: the view measured, the model applies. If that
        // moved the viewport, the frame just drawn is stale — redraw before
        // blocking on input rather than showing it until the next keypress.
        if model.apply_layout(&report) {
            continue;
        }

        // Blocking: nothing animates yet, so there is no reason to wake up. A
        // resize arrives as an event of its own and falls through to the draw.
        match event::read()? {
            Event::Key(key) => {
                if let Some(key) = translate(key) {
                    handle_key(&mut model, key);
                }
            }
            Event::Resize(_, _) => {}
            _ => {}
        }

        if model.quit {
            return Ok(());
        }
    }
}

/// crossterm's `KeyEvent` to ours. The only place the two vocabularies meet.
fn translate(key: KeyEvent) -> Option<Key> {
    // Windows emits Release for every key; without this filter every keypress
    // fires twice (X1).
    if key.kind != KeyEventKind::Press {
        return None;
    }
    // A chord is not a bare key. Without this, Ctrl+V would arrive as `v` and
    // fold the tree. Nothing is bound to a modifier yet, so they all stop here —
    // including Ctrl+C, which in raw mode is an ordinary key event rather than a
    // signal, and which Esc now replaces as the only way out.
    if key.modifiers.contains(KeyModifiers::CONTROL) || key.modifiers.contains(KeyModifiers::ALT) {
        return None;
    }
    let translated = match key.code {
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Enter => Key::Enter,
        KeyCode::Esc => Key::Esc,
        _ => return None,
    };
    Some(translated)
}
