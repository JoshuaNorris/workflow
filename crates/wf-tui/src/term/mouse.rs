//! The wheel, spelled for a child that asked to be told about the mouse.
//!
//! The same job as `keys.rs`, for the one mouse event the app passes on. A
//! child that switched mouse reporting on — Claude Code, `vim` with
//! `mouse=a`, htop — scrolls itself, and synthesised arrows would do something
//! else entirely: in Claude Code they cycle the prompt history (L3 D6).

use super::screen::{MouseEncoding, MouseMode, MouseReport};

/// xterm's button numbers for the wheel.
const WHEEL_UP: u32 = 64;
const WHEEL_DOWN: u32 = 65;

/// One notch of the wheel at `(col, row)` in the child's screen, zero-based, in
/// the spelling it asked for. `None` when it asked for no mouse at all, or
/// when the position is past what its spelling can carry.
pub fn encode_wheel(up: bool, col: u16, row: u16, mode: MouseMode) -> Option<Vec<u8>> {
    if mode.report == MouseReport::Off {
        return None;
    }
    let button = if up { WHEEL_UP } else { WHEEL_DOWN };
    // Every encoding counts from one.
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    match mode.encoding {
        MouseEncoding::Sgr => Some(format!("\x1b[<{button};{x};{y}M").into_bytes()),
        MouseEncoding::Legacy => {
            let byte = |v: u32| u8::try_from(v + 32).ok();
            Some(vec![0x1b, b'[', b'M', byte(button)?, byte(x)?, byte(y)?])
        }
        // The same three values, each as a UTF-8 character, so a position
        // past 223 fits.
        MouseEncoding::Utf8 => {
            let mut out = b"\x1b[M".to_vec();
            for v in [button, x, y] {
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
    }
}
