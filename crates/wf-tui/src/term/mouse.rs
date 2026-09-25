//! The mouse, spelled for a child that asked to be told about it.
//!
//! The same job as `keys.rs`, for the two mouse gestures the app passes on:
//! the wheel, and a left click. A child that switched mouse reporting on —
//! Claude Code, `vim` with `mouse=a`, htop — scrolls itself and places its own
//! cursor, and synthesised keys would do something else entirely: in Claude
//! Code arrows cycle the prompt history (L3 D6).
//!
//! There is one spelling function, not two, because the wheel and the click
//! differ only in which button number they carry. The encodings disagree about
//! how a release is said, and that disagreement lives in [`spell`] alone.

use super::screen::{MouseEncoding, MouseMode, MouseReport};

/// xterm's button numbers for the wheel.
const WHEEL_UP: u32 = 64;
const WHEEL_DOWN: u32 = 65;
/// And for the left button.
const LEFT: u32 = 0;
/// The legacy encodings have no room to say *which* button came back up, so
/// every release is button 3. SGR keeps the real button and changes the
/// terminator instead — which is part of why programs ask for SGR.
const LEGACY_RELEASE: u32 = 3;

/// One notch of the wheel at `(col, row)` in the child's screen, zero-based, in
/// the spelling it asked for. `None` when it asked for no mouse at all, or
/// when the position is past what its spelling can carry.
pub fn encode_wheel(up: bool, col: u16, row: u16, mode: MouseMode) -> Option<Vec<u8>> {
    let button = if up { WHEEL_UP } else { WHEEL_DOWN };
    spell(button, false, col, row, mode)
}

/// Half of a left click at `(col, row)`: the press when `press`, the release
/// otherwise. Same `None` rules as the wheel.
///
/// Both halves are real events and a child is entitled to both — `vim` acts on
/// the press, but a program that tracks a selection needs to hear the button
/// come back up or it never stops selecting.
///
/// **No modifiers.** xterm carries shift, alt and ctrl as bits inside the
/// button number, and this always sends a bare [`LEFT`], so a Ctrl+click is
/// reported to the child as an ordinary click — wrong rather than missing. The
/// fix is not here: [`crate::input::Mouse`] has no modifier field to read, so
/// the whole input path has to carry them first. Raised as its own ticket.
pub fn encode_click(press: bool, col: u16, row: u16, mode: MouseMode) -> Option<Vec<u8>> {
    spell(LEFT, !press, col, row, mode)
}

/// A button at a position, in the encoding the child chose.
fn spell(button: u32, release: bool, col: u16, row: u16, mode: MouseMode) -> Option<Vec<u8>> {
    if mode.report == MouseReport::Off {
        return None;
    }
    // Every encoding counts from one.
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    // Said once for the two encodings that share it, and deliberately not
    // hoisted over SGR, which is the one that keeps the button.
    let legacy_button = if release { LEGACY_RELEASE } else { button };
    match mode.encoding {
        MouseEncoding::Sgr => {
            let end = if release { 'm' } else { 'M' };
            Some(format!("\x1b[<{button};{x};{y}{end}").into_bytes())
        }
        MouseEncoding::Legacy => {
            let byte = |v: u32| u8::try_from(v + 32).ok();
            Some(vec![
                0x1b,
                b'[',
                b'M',
                byte(legacy_button)?,
                byte(x)?,
                byte(y)?,
            ])
        }
        // The same three values, each as a UTF-8 character, so a position
        // past 223 fits.
        MouseEncoding::Utf8 => {
            let mut out = b"\x1b[M".to_vec();
            for v in [legacy_button, x, y] {
                let ch = char::from_u32(v + 32).filter(|_| v + 32 < 2048)?;
                let mut utf8 = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(report: MouseReport, encoding: MouseEncoding) -> MouseMode {
        MouseMode { report, encoding }
    }

    #[test]
    fn sgr_spells_the_wheel_in_decimal_from_one() {
        let sgr = mode(MouseReport::Click, MouseEncoding::Sgr);
        assert_eq!(encode_wheel(true, 0, 0, sgr).unwrap(), b"\x1b[<64;1;1M");
        assert_eq!(encode_wheel(false, 9, 4, sgr).unwrap(), b"\x1b[<65;10;5M");
    }

    #[test]
    fn legacy_spells_it_in_three_bytes_and_gives_up_past_223() {
        let legacy = mode(MouseReport::Drag, MouseEncoding::Legacy);
        assert_eq!(
            encode_wheel(true, 0, 0, legacy).unwrap(),
            [0x1b, b'[', b'M', 96, 33, 33]
        );
        assert_eq!(encode_wheel(true, 300, 0, legacy), None);
    }

    #[test]
    fn utf8_carries_a_wide_position() {
        let utf8 = mode(MouseReport::Click, MouseEncoding::Utf8);
        let bytes = encode_wheel(false, 300, 0, utf8).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let chars: Vec<u32> = text.chars().skip(3).map(|c| c as u32).collect();
        assert_eq!(chars, [65 + 32, 301 + 32, 1 + 32]);
    }

    #[test]
    fn a_child_that_asked_for_nothing_is_sent_nothing() {
        let off = mode(MouseReport::Off, MouseEncoding::Sgr);
        assert_eq!(encode_wheel(true, 0, 0, off), None);
        assert_eq!(encode_click(true, 0, 0, off), None);
    }

    #[test]
    fn sgr_says_the_release_with_a_small_m_and_keeps_the_button() {
        let sgr = mode(MouseReport::Click, MouseEncoding::Sgr);
        assert_eq!(encode_click(true, 4, 2, sgr).unwrap(), b"\x1b[<0;5;3M");
        assert_eq!(encode_click(false, 4, 2, sgr).unwrap(), b"\x1b[<0;5;3m");
    }

    #[test]
    fn the_legacy_encodings_say_the_release_as_button_three() {
        for encoding in [MouseEncoding::Legacy, MouseEncoding::Utf8] {
            let m = mode(MouseReport::Click, encoding);
            assert_eq!(
                encode_click(true, 0, 0, m).unwrap(),
                [0x1b, b'[', b'M', 32, 33, 33],
                "the press carries the left button, {encoding:?}"
            );
            assert_eq!(
                encode_click(false, 0, 0, m).unwrap(),
                [0x1b, b'[', b'M', 35, 33, 33],
                "and the release carries three, {encoding:?}"
            );
        }
    }
}
