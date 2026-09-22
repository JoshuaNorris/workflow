//! Keys and pastes, turned into the bytes a child reads.
//!
//! **Scaffolding**, like the rest of `term/` below the seam. D5 puts this in
//! Layer 1 as `encode_key(chord, child_flags)`, next to the emulator, because it
//! is the inverse of parsing and the emulator is what knows which modes the
//! child has asked for. Until Layer 1 exists it lives here and reads the modes
//! from `LocalScreen`, and when Layer 1 arrives it goes with it.
//!
//! Legacy xterm encoding only — no kitty keyboard protocol. crossterm cannot
//! deliver the chords that would need it on Windows (X2), and legacy is what
//! ConPTY translates back into console key events for programs that read them.

use crate::input::{Key, KeyChord, Mods};

/// What the child has asked of its input. Read from the emulator on every key,
/// because a program can flip either one at any moment — vim sets application
/// cursor keys on entry and clears them on exit.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct InputModes {
    /// DECCKM: arrows and Home/End as `ESC O x` rather than `ESC [ x`.
    pub app_cursor: bool,
    /// Mode 2004: the child wants a paste marked as one.
    pub bracketed_paste: bool,
}

const ESC: u8 = 0x1b;
const PASTE_START: &[u8] = b"\x1b[200~";
const PASTE_END: &[u8] = b"\x1b[201~";

/// `None` for a chord legacy encoding has no spelling for — Ctrl+digit, say —
/// which is dropped rather than guessed at.
pub fn encode_key(chord: KeyChord, modes: InputModes) -> Option<Vec<u8>> {
    let KeyChord { key, mods } = chord;
    // xterm's modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    let param = 1 + mods.shift as u8 + 2 * mods.alt as u8 + 4 * mods.ctrl as u8;

    let bytes = match key {
        Key::Char(c) => return encode_char(c, mods),
        Key::Enter => alt_prefixed(mods, b"\r"),
        Key::Tab if mods.shift => b"\x1b[Z".to_vec(),
        Key::Tab => alt_prefixed(mods, b"\t"),
        // DEL, which is what every terminal sends for Backspace today; Ctrl
        // gets BS, the one legacy distinction a line editor can act on.
        Key::Backspace if mods.ctrl => alt_prefixed(mods, &[0x08]),
        Key::Backspace => alt_prefixed(mods, &[0x7f]),
        Key::Esc => alt_prefixed(mods, &[ESC]),
        Key::Up => cursor(b'A', param, modes),
        Key::Down => cursor(b'B', param, modes),
        Key::Right => cursor(b'C', param, modes),
        Key::Left => cursor(b'D', param, modes),
        Key::Home => cursor(b'H', param, modes),
        Key::End => cursor(b'F', param, modes),
        Key::Insert => tilde(2, param),
        Key::Delete => tilde(3, param),
        Key::PageUp => tilde(5, param),
        Key::PageDown => tilde(6, param),
        Key::F(n @ 1..=4) => {
            let last = b'P' + (n - 1);
            if param == 1 {
                vec![ESC, b'O', last]
            } else {
                csi(&format!("1;{param}"), last)
            }
        }
        Key::F(n) => tilde(function_code(n)?, param),
    };
    Some(bytes)
}

/// A paste, as the child should receive it.
///
/// Newlines become carriage returns, because that is what the Enter key sends
/// and what a real terminal sends for a pasted newline — a `\n` reaches a
/// Windows console program as Ctrl+Enter, or as nothing. The markers go on only
/// when the child asked for them: a plain shell that never set mode 2004 would
/// print them as text.
pub fn encode_paste(text: &str, modes: InputModes) -> Vec<u8> {
    let normalised = text.replace("\r\n", "\r").replace('\n', "\r");
    if !modes.bracketed_paste {
        return normalised.into_bytes();
    }
    // A pasted end marker would end the paste early and run the rest as typed
    // input. Stripping it is what every terminal that brackets does.
    let body = normalised.replace("\x1b[201~", "");
    let mut out = Vec::with_capacity(body.len() + PASTE_START.len() + PASTE_END.len());
    out.extend_from_slice(PASTE_START);
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(PASTE_END);
    out
}

fn encode_char(c: char, mods: Mods) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    if mods.alt {
        out.push(ESC);
    }
    if mods.ctrl {
        out.push(ctrl_byte(c)?);
    } else {
        let mut buf = [0u8; 4];
        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
    }
    Some(out)
}

/// The C0 byte a Ctrl chord stands for. Letters have one, and so do the
/// punctuation marks beside them in ASCII and the digits xterm maps onto those
/// (`Ctrl+[` is Esc, and so is `Ctrl+3`); everything else does not.
fn ctrl_byte(c: char) -> Option<u8> {
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        ' ' | '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

fn alt_prefixed(mods: Mods, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    if mods.alt {
        out.push(ESC);
    }
    out.extend_from_slice(bytes);
    out
}

/// Arrows, Home and End. Application mode applies only unmodified — with a
/// modifier, xterm always uses the CSI form, and so does everything that reads
/// it.
fn cursor(last: u8, param: u8, modes: InputModes) -> Vec<u8> {
    if param != 1 {
        return csi(&format!("1;{param}"), last);
    }
    if modes.app_cursor {
        vec![ESC, b'O', last]
    } else {
        vec![ESC, b'[', last]
    }
}

fn tilde(code: u8, param: u8) -> Vec<u8> {
    if param == 1 {
        csi(&code.to_string(), b'~')
    } else {
        csi(&format!("{code};{param}"), b'~')
    }
}

fn csi(params: &str, last: u8) -> Vec<u8> {
    let mut out = vec![ESC, b'['];
    out.extend_from_slice(params.as_bytes());
    out.push(last);
    out
}

/// F5 and up. The gaps — 16 and 22 — are historical, and every terminal keeps
/// them.
fn function_code(n: u8) -> Option<u8> {
    Some(match n {
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: InputModes = InputModes {
        app_cursor: false,
        bracketed_paste: false,
    };

    fn key(chord: KeyChord) -> Vec<u8> {
        encode_key(chord, PLAIN).expect("encodable")
    }

    #[test]
    fn printable_characters_are_their_utf8() {
        assert_eq!(key(KeyChord::char('a')), b"a");
        assert_eq!(key(KeyChord::char('é')), "é".as_bytes());
    }

    #[test]
    fn ctrl_letters_are_control_bytes_and_alt_is_an_escape_prefix() {
        assert_eq!(key(KeyChord::ctrl(Key::Char('c'))), [0x03]);
        assert_eq!(key(KeyChord::new(Key::Char('b'), Mods::ALT)), b"\x1bb");
        assert_eq!(encode_key(KeyChord::ctrl(Key::Char('1')), PLAIN), None);
    }

    #[test]
    fn enter_is_a_carriage_return() {
        assert_eq!(key(KeyChord::plain(Key::Enter)), b"\r");
        assert_eq!(key(KeyChord::new(Key::Tab, Mods::SHIFT)), b"\x1b[Z");
        assert_eq!(key(KeyChord::plain(Key::Backspace)), [0x7f]);
    }

    #[test]
    fn arrows_follow_the_childs_cursor_mode_unless_modified() {
        let app = InputModes {
            app_cursor: true,
            ..PLAIN
        };
        assert_eq!(key(KeyChord::plain(Key::Up)), b"\x1b[A");
        assert_eq!(
            encode_key(KeyChord::plain(Key::Up), app).unwrap(),
            b"\x1bOA"
        );
        assert_eq!(
            encode_key(KeyChord::ctrl(Key::Right), app).unwrap(),
            b"\x1b[1;5C"
        );
    }

    #[test]
    fn editing_and_function_keys() {
        assert_eq!(key(KeyChord::plain(Key::Delete)), b"\x1b[3~");
        assert_eq!(key(KeyChord::new(Key::PageUp, Mods::SHIFT)), b"\x1b[5;2~");
        assert_eq!(key(KeyChord::plain(Key::F(1))), b"\x1bOP");
        assert_eq!(key(KeyChord::plain(Key::F(5))), b"\x1b[15~");
        assert_eq!(key(KeyChord::plain(Key::F(12))), b"\x1b[24~");
    }

    #[test]
    fn a_paste_is_marked_only_when_the_child_asked() {
        assert_eq!(encode_paste("one\ntwo", PLAIN), b"one\rtwo");
        let bracketed = InputModes {
            bracketed_paste: true,
            ..PLAIN
        };
        assert_eq!(
            encode_paste("one\r\ntwo", bracketed),
            b"\x1b[200~one\rtwo\x1b[201~"
        );
    }

    #[test]
    fn a_pasted_end_marker_cannot_end_the_paste() {
        let bracketed = InputModes {
            bracketed_paste: true,
            ..PLAIN
        };
        assert_eq!(
            encode_paste("a\x1b[201~rm -rf", bracketed),
            b"\x1b[200~arm -rf\x1b[201~"
        );
    }
}
