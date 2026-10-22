//! Stage 1: whatever the terminal sent, normalised once (D5).
//!
//! This is one of exactly two files allowed to name `termina` (D1), and
//! `tests/structure.rs` enforces it. Everything downstream sees a [`KeyChord`],
//! which is why the same `update` runs under a real terminal and under
//! `TestBackend`.
//!
//! The normalisations are not hypothetical. Each one is a real disagreement
//! between terminals that would otherwise leak into the keymap:
//!
//! * A terminal speaking the kitty keyboard protocol reports `Release` and
//!   `Repeat` as well as `Press`. Unfiltered, every binding fires twice — the
//!   bug X1 recorded for crossterm on Windows. Only presses are keys here, and
//!   auto-repeat still arrives, as repeated presses, everywhere that matters.
//! * `Shift+j` may arrive as `Char('J')` with the shift bit set or clear. The
//!   character already carries the case, so the bit is dropped: one chord, not
//!   two, and a keymap that cannot silently half-match.
//! * `BackTab` is `Shift+Tab` wearing a different name.
//! * In raw mode Enter may arrive as `Char('\r')`, and a `Ctrl`+letter may
//!   arrive as the C0 control byte itself rather than as a letter plus a flag.

use ratatui::termina::event::{
    KeyCode, KeyEvent, KeyEventKind, Modifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::{Key, KeyChord, Mods, Mouse, MouseKind};

/// `None` for a key we have no vocabulary for, and for every event that is not
/// a press.
pub fn from_event(event: KeyEvent) -> Option<KeyChord> {
    if event.kind != KeyEventKind::Press {
        return None;
    }
    let mut mods = Mods {
        ctrl: event.modifiers.contains(Modifiers::CONTROL),
        alt: event.modifiers.contains(Modifiers::ALT),
        shift: event.modifiers.contains(Modifiers::SHIFT),
    };

    let key = match event.code {
        KeyCode::Char(c) => return Some(normalise_char(c, mods)),
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Enter => Key::Enter,
        KeyCode::Escape => Key::Esc,
        KeyCode::Tab => Key::Tab,
        KeyCode::BackTab => {
            mods.shift = true;
            Key::Tab
        }
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Insert => Key::Insert,
        KeyCode::Function(n) => Key::F(n),
        _ => return None,
    };
    Some(KeyChord { key, mods })
}

/// The character cases, kept out of the match above because there are four of
/// them and they are the ones that actually differ between terminals.
fn normalise_char(c: char, mods: Mods) -> KeyChord {
    // A bare control byte is a Ctrl chord that lost its flag on the way in.
    // 0x09 and 0x0d are excluded: those are Tab and Enter, which have keys of
    // their own and must not become Ctrl+I and Ctrl+M.
    // NUL is Ctrl+Space, and would otherwise be a letter one before `a`.
    if c == '\0' {
        return KeyChord::new(Key::Char(' '), Mods { ctrl: true, ..mods });
    }
    if (c as u32) < 0x20 && c != '\t' && c != '\r' && c != '\n' && c != '\u{1b}' {
        let letter = (b'a' + (c as u8) - 1) as char;
        return KeyChord::new(Key::Char(letter), Mods { ctrl: true, ..mods });
    }
    let key = match c {
        '\r' | '\n' => Key::Enter,
        '\t' => Key::Tab,
        '\u{1b}' => Key::Esc,
        // The character carries the case; the shift bit would only split one
        // binding into two that can never both be typed.
        _ => {
            return KeyChord::new(
                Key::Char(c),
                Mods {
                    shift: false,
                    ..mods
                },
            )
        }
    };
    KeyChord::new(key, mods)
}

/// A mouse event, when it is one the app acts on: the wheel, and the left
/// button going down, moving while held, and coming back up. A move with no
/// button held is dropped here — the host is never asked for one anyway.
///
/// **Left only, and the right and middle buttons go with the rest.** Nothing
/// downstream has a vocabulary for them, so htop's right-click menu and vim's
/// middle-click paste do nothing through the pane. Left is the button
/// click-to-place-cursor uses, which is what the pane's click was added for
/// (T2); each of the other two is one more arm of the match below and one more
/// `MouseKind`, to be added when something actually wants them.
///
/// **The drag and the release are kept for the pane's own selection**, not for
/// the child: a child that asked for mouse reports is still told about a click
/// as one press and an invented release, at the press (see `update/mouse.rs`).
/// What comes after the press is ours — dragging highlights text to copy.
///
/// **The modifiers come through as they arrived** (T25), and unlike a letter's
/// shift bit (above) none of them is dropped. The reason the two differ: a
/// character already carries its own case, so the shift bit beside it is
/// redundant and would split one binding in two — whereas a Shift+click is a
/// different report from a click, and the only reader of these is a child that
/// asked to be told what the mouse did.
pub fn from_mouse(event: MouseEvent) -> Option<Mouse> {
    let kind = match event.kind {
        MouseEventKind::ScrollUp => MouseKind::WheelUp,
        MouseEventKind::ScrollDown => MouseKind::WheelDown,
        MouseEventKind::Down(MouseButton::Left) => MouseKind::Click,
        MouseEventKind::Drag(MouseButton::Left) => MouseKind::Drag,
        MouseEventKind::Up(MouseButton::Left) => MouseKind::Release,
        _ => return None,
    };
    Some(Mouse {
        kind,
        col: event.column,
        row: event.row,
        mods: Mods {
            ctrl: event.modifiers.contains(Modifiers::CONTROL),
            alt: event.modifiers.contains(Modifiers::ALT),
            shift: event.modifiers.contains(Modifiers::SHIFT),
        },
    })
}
