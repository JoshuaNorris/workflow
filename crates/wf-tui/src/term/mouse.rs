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
//!
//! **What was held goes in the button number too** (T25), which is where
//! xterm puts it and why there is no separate modifier parameter here the way
//! `keys.rs` has one. It is the same arithmetic in all three encodings — the
//! bits are added to whatever button is being reported, release included.

use crate::input::Mods;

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

/// xterm's modifier bits, added into the button number.
///
/// **Not the same numbering as a key's** — `keys.rs` spells a modified key
/// with xterm's `1 + shift + 2·alt + 4·ctrl` parameter, and these are 4, 8 and
/// 16 in a different order. Two tables for one idea is xterm's doing, not
/// ours, and conflating them is the obvious way to get this wrong.
const SHIFT: u32 = 4;
const ALT: u32 = 8;
const CTRL: u32 = 16;

/// The bits for what was held, to be added to a button number.
fn held(mods: Mods) -> u32 {
    let bit = |on: bool, value: u32| if on { value } else { 0 };
    bit(mods.shift, SHIFT) + bit(mods.alt, ALT) + bit(mods.ctrl, CTRL)
}

/// One notch of the wheel at `(col, row)` in the child's screen, zero-based, in
/// the spelling it asked for. `None` when it asked for no mouse at all, or
/// when the position is past what its spelling can carry.
///
/// **The wheel carries modifiers as the click does** (T25). It was a near
/// thing: nothing was asking for it, and Shift+wheel is the one combination a
/// host terminal is most likely to keep for its own scrollback and never pass
/// on. It is here anyway because the alternative is a spelling that tells the
/// truth about one gesture and not the other, for no reason either could be
/// explained by — and because Shift+wheel is a real horizontal scroll in real
/// programs. Note that this is only the *reported* wheel: the wheel we turn
/// into arrow keys, and the wheel that scrolls our own history, ignore what
/// was held, because neither is a mouse report and a modified arrow would be
/// an invention.
pub fn encode_wheel(up: bool, col: u16, row: u16, mods: Mods, mode: MouseMode) -> Option<Vec<u8>> {
    let button = if up { WHEEL_UP } else { WHEEL_DOWN };
    spell(button, false, col, row, mods, mode)
}

/// Half of a left click at `(col, row)`: the press when `press`, the release
/// otherwise. Same `None` rules as the wheel.
///
/// Both halves are real events and a child is entitled to both — `vim` acts on
/// the press, but a program that tracks a selection needs to hear the button
/// come back up or it never stops selecting.
///
/// **Both halves carry the modifiers**, including the legacy release, whose
/// button number is 3 and 3 plus the bits with something held. xterm reports it
/// that way and a child that matched only the bare 3 would miss the release of
/// a click it had already been told about.
pub fn encode_click(
    press: bool,
    col: u16,
    row: u16,
    mods: Mods,
    mode: MouseMode,
) -> Option<Vec<u8>> {
    spell(LEFT, !press, col, row, mods, mode)
}

/// A button at a position, in the encoding the child chose.
fn spell(
    button: u32,
    release: bool,
    col: u16,
    row: u16,
    mods: Mods,
    mode: MouseMode,
) -> Option<Vec<u8>> {
    if mode.report == MouseReport::Off {
        return None;
    }
    // Every encoding counts from one.
    let (x, y) = (col as u32 + 1, row as u32 + 1);
    let button = button + held(mods);
    // Said once for the two encodings that share it, and deliberately not
    // hoisted over SGR, which is the one that keeps the button.
    let legacy_button = if release {
        LEGACY_RELEASE + held(mods)
    } else {
        button
    };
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

    const BARE: Mods = Mods::NONE;

    fn mode(report: MouseReport, encoding: MouseEncoding) -> MouseMode {
        MouseMode { report, encoding }
    }

    #[test]
    fn sgr_spells_the_wheel_in_decimal_from_one() {
        let sgr = mode(MouseReport::Click, MouseEncoding::Sgr);
        assert_eq!(
            encode_wheel(true, 0, 0, BARE, sgr).unwrap(),
            b"\x1b[<64;1;1M"
        );
        assert_eq!(
            encode_wheel(false, 9, 4, BARE, sgr).unwrap(),
            b"\x1b[<65;10;5M"
        );
    }

    #[test]
    fn legacy_spells_it_in_three_bytes_and_gives_up_past_223() {
        let legacy = mode(MouseReport::Drag, MouseEncoding::Legacy);
        assert_eq!(
            encode_wheel(true, 0, 0, BARE, legacy).unwrap(),
            [0x1b, b'[', b'M', 96, 33, 33]
        );
        assert_eq!(encode_wheel(true, 300, 0, BARE, legacy), None);
    }

    #[test]
    fn utf8_carries_a_wide_position() {
        let utf8 = mode(MouseReport::Click, MouseEncoding::Utf8);
        let bytes = encode_wheel(false, 300, 0, BARE, utf8).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let chars: Vec<u32> = text.chars().skip(3).map(|c| c as u32).collect();
        assert_eq!(chars, [65 + 32, 301 + 32, 1 + 32]);
    }

    #[test]
    fn a_child_that_asked_for_nothing_is_sent_nothing() {
        let off = mode(MouseReport::Off, MouseEncoding::Sgr);
        assert_eq!(encode_wheel(true, 0, 0, BARE, off), None);
        assert_eq!(encode_click(true, 0, 0, BARE, off), None);
    }

    #[test]
    fn sgr_says_the_release_with_a_small_m_and_keeps_the_button() {
        let sgr = mode(MouseReport::Click, MouseEncoding::Sgr);
        assert_eq!(
            encode_click(true, 4, 2, BARE, sgr).unwrap(),
            b"\x1b[<0;5;3M"
        );
        assert_eq!(
            encode_click(false, 4, 2, BARE, sgr).unwrap(),
            b"\x1b[<0;5;3m"
        );
    }

    #[test]
    fn the_legacy_encodings_say_the_release_as_button_three() {
        for encoding in [MouseEncoding::Legacy, MouseEncoding::Utf8] {
            let m = mode(MouseReport::Click, encoding);
            assert_eq!(
                encode_click(true, 0, 0, BARE, m).unwrap(),
                [0x1b, b'[', b'M', 32, 33, 33],
                "the press carries the left button, {encoding:?}"
            );
            assert_eq!(
                encode_click(false, 0, 0, BARE, m).unwrap(),
                [0x1b, b'[', b'M', 35, 33, 33],
                "and the release carries three, {encoding:?}"
            );
        }
    }

    /// The whole of T25 in one assertion: the button number is the thing that
    /// changes, and a Ctrl+click said as a bare 0 is a *wrong* report.
    #[test]
    fn what_was_held_is_added_to_the_button_number() {
        let sgr = mode(MouseReport::Click, MouseEncoding::Sgr);
        let click = |mods| encode_click(true, 0, 0, mods, sgr).unwrap();
        assert_eq!(click(Mods::CTRL), b"\x1b[<16;1;1M");
        assert_eq!(click(Mods::SHIFT), b"\x1b[<4;1;1M");
        assert_eq!(click(Mods::ALT), b"\x1b[<8;1;1M");
        assert_eq!(
            click(Mods {
                ctrl: true,
                alt: true,
                shift: true
            }),
            b"\x1b[<28;1;1M",
            "and they add rather than replacing one another"
        );
    }

    /// The release too, in every encoding. A child told about a Ctrl+press and
    /// then about a bare release has been told the button is still down.
    #[test]
    fn the_release_carries_what_the_press_carried() {
        let sgr = mode(MouseReport::Click, MouseEncoding::Sgr);
        assert_eq!(
            encode_click(false, 0, 0, Mods::CTRL, sgr).unwrap(),
            b"\x1b[<16;1;1m"
        );
        let legacy = mode(MouseReport::Click, MouseEncoding::Legacy);
        assert_eq!(
            encode_click(false, 0, 0, Mods::CTRL, legacy).unwrap(),
            [0x1b, b'[', b'M', 32 + 3 + 16, 33, 33],
            "three plus the bits, which is what xterm sends"
        );
    }

    /// Decided rather than inherited (T25): the reported wheel says what was
    /// held, because a spelling that is truthful about one gesture and not the
    /// other is harder to explain than either rule on its own.
    #[test]
    fn the_wheel_says_what_was_held_as_well() {
        let sgr = mode(MouseReport::Click, MouseEncoding::Sgr);
        assert_eq!(
            encode_wheel(true, 0, 0, Mods::SHIFT, sgr).unwrap(),
            b"\x1b[<68;1;1M"
        );
        let legacy = mode(MouseReport::Click, MouseEncoding::Legacy);
        assert_eq!(
            encode_wheel(true, 0, 0, Mods::CTRL, legacy).unwrap(),
            [0x1b, b'[', b'M', 32 + 64 + 16, 33, 33],
            "and the legacy byte still fits with everything held"
        );
    }
}
