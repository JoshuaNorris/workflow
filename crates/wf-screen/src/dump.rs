//! A screen turned back into the bytes that would draw it (L1 M1.3).
//!
//! `alacritty_terminal` has no serializer. That was the one thing published
//! `vt100` had that it does not (L1 D1), and this is the dumper L1 D1 budgeted
//! for when it chose an emulator without one. Feed what [`dump`] returns to a
//! **fresh emulator of the same size** and it draws the same screen: the same
//! characters, the same colours and attributes, and the cursor where it was.
//!
//! **Nothing calls this yet, on purpose.** Its consumer is the restore series
//! (R2), which is parked, and a fake caller to make it look used would be
//! worse than none. What earns its place today is the round trip in
//! `tests/dump.rs`: every recorded fixture is played, dumped, and played
//! again, and the two screens must match. That is as much a test of the
//! emulator as of the dumper, and the emulator has plenty of callers.
//!
//! # What a dump does not carry
//!
//! A dumper with a silent gap is worse than one with a documented one. Two of
//! these are not gaps in the dumper at all — they are things [`Grid`] has no
//! field for — and they are the ones R2 will meet first.
//!
//! * **Whether the cursor is waiting to wrap.** A child that has just printed
//!   a full-width line leaves the cursor parked past the last column, and the
//!   emulator remembers that the *next* character belongs on the next row. A
//!   `Grid` has nowhere to say so, so a replay starts with that forgotten:
//!   feed `abcdefgh` to an 8×3 screen and then `Z`, and live you get `abcdefgh`
//!   then `Z` on the row below, restored you get `abcdefgZ`. A shell sitting at
//!   the end of a wrapped line is in that state constantly. Note that the two
//!   grids compare **equal**, so nothing in this suite can see it.
//! * **Which lines were wrapped.** The emulator flags a row that ran into the
//!   next one; a [`Line`] does not. A restored pane therefore reflows
//!   differently from the original the first time it is resized.
//!
//!   Together those two mean **a dump is not yet enough for a restore that
//!   survives a resize.** Closing them is a change to `Grid`, not to this file.
//!
//! * **Scrollback, and the line numbering with it.** A `Grid` is the visible
//!   screen and nothing else, so `History` comes out of the replay at zero
//!   whatever it was. Scrollback is fetched by number (L3 D6), never pushed,
//!   and restoring it is R2's problem rather than this one's.
//! * **The primary screen behind an alternate one.** Same reason: the `Grid`
//!   only ever holds the one that is showing.
//! * **Pending parser state** — half a sequence that had not finished
//!   arriving. A dump is taken from the grid, which by definition holds only
//!   what has already been drawn.
//! * **The pen.** What the child had set when the dump was taken is lost. The
//!   bytes end with SGR 0 so that whatever is printed *after* a dump starts
//!   plain, which is a guess at the least surprising answer and is the one
//!   thing here no test checks — a `Grid` carries no pen, so there is nothing
//!   to check it against.
//! * **Modes a `Grid` has no field for**: the active character set (G0/G1),
//!   application keypad, the kitty-keyboard flags, and alternate scroll. Also
//!   **auto-wrap**, which is why a dump does not touch it: switching it back
//!   on at the end would assert a mode the dump never knew.
//! * **Underline style and colour.** `attrs` collapses a curly, dotted,
//!   dashed or double underline into the one `UNDERLINE` bit, and has no
//!   colour, so all of them replay as a plain underline in the text colour.
//! * **Everything else the emulator knows that a `Grid` does not carry**: the
//!   scroll region, origin mode, tab stops, the saved cursor, the window
//!   title, the cursor's shape and blink, and focus reporting.
//! * **Where a hidden cursor was.** A `Grid` records that it is hidden and not
//!   where; a dump hides it and leaves it wherever the last row put it.

use wf_core::screen::{attr, color, Cell, Grid, Line, Modes, MouseEncoding, MouseReport};

/// The grid as VT bytes, for a fresh emulator of the same size.
pub fn dump(grid: &Grid) -> Vec<u8> {
    let mut out = Vec::new();
    // The alternate screen first: switching to it clears whatever is there, so
    // anything painted before this would be painted over.
    if grid.modes.alt_screen {
        out.extend_from_slice(b"\x1b[?1049h");
    }

    let mut pen = Pen::PLAIN;
    for (row, line) in grid.lines.iter().enumerate() {
        paint(&mut out, &mut pen, row, line);
    }

    // See the pen in the list above: nothing checks this, because there is
    // nothing in a `Grid` to check it against.
    out.extend_from_slice(b"\x1b[0m");
    modes(&mut out, &grid.modes);
    place_cursor(&mut out, grid.cursor);
    out
}

/// One row, or nothing at all when it is blank: a fresh emulator's rows are
/// already blank, and the great majority of a screen usually is.
///
/// Every cell worth writing is written at a column this says out loud rather
/// than by counting on the last character to have moved the cursor one place
/// on. Two things make that counting wrong — a gap of blanks that is cheaper
/// to skip than to print, and a tab, which lands wherever the tab stops say.
///
/// `at` is only ever an optimisation: being wrong about where the cursor is
/// costs a cursor move that was not needed and nothing else, and the only test
/// that polices it at all is the one that checks a gap is not spelled out in
/// spaces.
fn paint(out: &mut Vec<u8>, pen: &mut Pen, row: usize, line: &Line) {
    let Some(last) = line.0.iter().rposition(|cell| *cell != Cell::blank()) else {
        return;
    };
    let cols = line.0.len();
    // Where the cursor is, when we know. `None` after a tab.
    let mut at = None;
    for (col, cell) in line.0[..=last].iter().enumerate() {
        // The right half of a wide character holds nothing and is not printed:
        // printing the character itself is what puts it there. A blank is not
        // printed either, because the row it is going onto is already blank.
        if cell.1 == 0 || *cell == Cell::blank() {
            continue;
        }
        // A wide character with one column left to put it in. The emulator
        // never leaves one there — it parks a spacer and wraps the glyph — but
        // a `Grid` arrives over the wire and is not checked, and printing this
        // would wrap into the row below and corrupt a row that was right.
        // Dropping the character loses one cell; wrapping loses a row.
        if cell.1 == 2 && col + 2 > cols {
            continue;
        }
        if at != Some(col) {
            move_to(out, row, col);
        }
        // A tab in a cell is the emulator's own doing. `put_tab` writes the
        // tab character into the cell the cursor is on — and *only* the
        // character, `if cell.c == ' ' { cell.c = c }` — then jumps to the
        // next tab stop. So the cell keeps whatever style was already there,
        // which on the fresh row being painted is none. A tab cell that was
        // styled has to have that style painted first, as a space, with the
        // cursor put back before the tab goes out.
        if cell.0 == '\t' {
            if style_of(cell) != Pen::PLAIN {
                style(out, pen, cell);
                out.push(b' ');
                move_to(out, row, col);
            }
            out.push(b'\t');
            at = None;
            continue;
        }
        style(out, pen, cell);
        write_char(out, cell.0);
        for mark in &cell.5 {
            write_char(out, *mark);
        }
        at = Some(col + cell.1 as usize);
    }
}

/// One character, or a space where a control character somehow reached a cell.
/// The parser never puts one there — a tab, handled above, is the only control
/// the emulator writes into the grid — but writing one back out raw would be
/// read as a command rather than as text, and a dump that moves the cursor by
/// accident is worse than a dump with a space in it.
fn write_char(out: &mut Vec<u8>, c: char) {
    let mut buf = [0u8; 4];
    if (c as u32) < 0x20 || c == '\u{7f}' {
        out.push(b' ');
        return;
    }
    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
}

/// Everything SGR says about a cell. Compared as a whole rather than attribute
/// by attribute, because the sequence written for a change is a reset and a
/// full restatement — the shortest thing that is always right.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Pen {
    attrs: u8,
    fg: u32,
    bg: u32,
}

impl Pen {
    /// What a fresh emulator draws with, so a screen of plain text emits no
    /// SGR at all.
    const PLAIN: Pen = Pen {
        attrs: 0,
        fg: color::DEFAULT,
        bg: color::DEFAULT,
    };
}

fn style_of(cell: &Cell) -> Pen {
    Pen {
        attrs: cell.2,
        fg: cell.3,
        bg: cell.4,
    }
}

fn style(out: &mut Vec<u8>, pen: &mut Pen, cell: &Cell) {
    let want = style_of(cell);
    if *pen == want {
        return;
    }
    let mut params = vec!["0".to_string()];
    for (bit, code) in [
        (attr::BOLD, "1"),
        (attr::DIM, "2"),
        (attr::ITALIC, "3"),
        (attr::UNDERLINE, "4"),
        (attr::REVERSE, "7"),
        (attr::HIDDEN, "8"),
        (attr::STRIKE, "9"),
    ] {
        if want.attrs & bit != 0 {
            params.push(code.to_string());
        }
    }
    colour(&mut params, want.fg, 38);
    colour(&mut params, want.bg, 48);
    push(out, &format!("\x1b[{}m", params.join(";")));
    *pen = want;
}

/// A colour, as the parameters that set it. The default one says nothing: the
/// leading reset has already put it back.
///
/// Every index is written the 256-colour way, including the first sixteen,
/// because one rule is better than three — `30`–`37`, then `90`–`97`, then
/// `38;5;n` — and there is nothing to be faithful to: `color::indexed` does
/// not record which spelling the child used, and the emulator maps `SGR 31`
/// and `SGR 38;5;1` to the same palette entry. The suite cannot tell the two
/// apart, and would stay green if this wrote the short form instead.
fn colour(params: &mut Vec<String>, value: u32, base: u8) {
    match color::decode(value) {
        color::Decoded::Default => {}
        color::Decoded::Indexed(i) => {
            params.push(format!("{base};5;{i}"));
        }
        color::Decoded::Rgb(r, g, b) => {
            params.push(format!("{base};2;{r};{g};{b}"));
        }
    }
}

/// The modes the emulator reports and a `Grid` carries: how arrows are
/// spelled, whether a paste is marked, and what the mouse reports. The ones it
/// does not carry are in the list at the top of this file.
///
/// Only the ones that are on are written. A fresh emulator has all of them off
/// bar the cursor, so switching one off would be saying nothing twice.
fn modes(out: &mut Vec<u8>, modes: &Modes) {
    if modes.app_cursor {
        out.extend_from_slice(b"\x1b[?1h");
    }
    if modes.bracketed_paste {
        out.extend_from_slice(b"\x1b[?2004h");
    }
    // The three reporting modes are mutually exclusive, and so are the two
    // encodings, so one of each says all there is to say.
    let report = match modes.mouse.report {
        MouseReport::Off => None,
        MouseReport::Click => Some(&b"\x1b[?1000h"[..]),
        MouseReport::Drag => Some(&b"\x1b[?1002h"[..]),
        MouseReport::Motion => Some(&b"\x1b[?1003h"[..]),
    };
    let encoding = match modes.mouse.encoding {
        MouseEncoding::Legacy => None,
        MouseEncoding::Utf8 => Some(&b"\x1b[?1005h"[..]),
        MouseEncoding::Sgr => Some(&b"\x1b[?1006h"[..]),
    };
    for bytes in [report, encoding].into_iter().flatten() {
        out.extend_from_slice(bytes);
    }
}

fn place_cursor(out: &mut Vec<u8>, cursor: Option<(u16, u16)>) {
    match cursor {
        // Saturating, because a `Grid` is deserialised off the wire and a
        // daemon that says the cursor is at the `u16` ceiling must not be able
        // to take the process down with an overflow.
        Some((col, row)) => push(
            out,
            &format!("\x1b[{};{}H", row.saturating_add(1), col.saturating_add(1)),
        ),
        // A grid says the cursor is hidden and not where it is hiding, so
        // there is nowhere to put it back.
        None => out.extend_from_slice(b"\x1b[?25l"),
    }
}

/// A cursor move to a cell being painted. Both are `usize` indices into the
/// grid's own rows and columns, so neither can be near the ceiling that
/// [`place_cursor`] guards against.
fn move_to(out: &mut Vec<u8>, row: usize, col: usize) {
    push(out, &format!("\x1b[{};{}H", row + 1, col + 1));
}

fn push(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(text.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Screen;

    /// What `bytes` draw at this size, and what the same screen draws after a
    /// dump and a replay into a fresh emulator.
    fn round_trip(cols: u16, rows: u16, bytes: &[u8]) -> (Grid, Grid) {
        let mut screen = Screen::new(cols, rows);
        screen.feed(bytes);
        let before = screen.grid();

        let mut replayed = Screen::new(cols, rows);
        replayed.feed(&dump(&before));
        (before, replayed.grid())
    }

    /// The two grids with the line numbering set aside — the one thing a dump
    /// cannot carry, because a `Grid` is the visible screen and no more.
    fn same(before: &Grid, after: &Grid) {
        let mut before = before.clone();
        let mut after = after.clone();
        before.history = Default::default();
        after.history = Default::default();
        assert_eq!(before, after);
    }

    #[test]
    fn plain_text_and_the_cursor_come_back() {
        let (before, after) = round_trip(10, 3, b"hi\r\nthere");
        assert_eq!(before.cursor, Some((5, 1)));
        same(&before, &after);
    }

    #[test]
    fn a_blank_screen_dumps_to_almost_nothing() {
        let grid = Grid::blank(80, 24);
        let bytes = dump(&grid);
        assert!(
            !bytes.contains(&b'H'),
            "no row is worth a cursor move: {bytes:?}"
        );
        let mut replayed = Screen::new(80, 24);
        replayed.feed(&bytes);
        assert_eq!(replayed.grid().lines, grid.lines);
    }

    #[test]
    fn colours_and_attributes_come_back() {
        let (before, after) = round_trip(
            20,
            2,
            b"\x1b[1;3;4;9;31;48;2;1;2;3mA\x1b[0m B\x1b[2;7;38;5;200mC\x1b[8mD",
        );
        let cell = &before.lines[0].0[0];
        assert_eq!(cell.3, color::indexed(1), "the fixture is actually styled");
        assert_eq!(cell.4, color::rgb(1, 2, 3));
        same(&before, &after);
    }

    #[test]
    fn a_wide_character_and_its_combining_marks_come_back() {
        let (before, after) = round_trip(12, 1, "a\u{0301}字x".as_bytes());
        assert_eq!(before.lines[0].0[0].5, vec!['\u{0301}'], "a real accent");
        assert_eq!(before.lines[0].0[1].1, 2, "and a real wide character");
        same(&before, &after);
    }

    #[test]
    fn a_full_bottom_row_comes_back_without_taking_the_screen_with_it() {
        // The emulator defers the wrap a full row asks for, and the cursor
        // move that starts the next row cancels it, so this passes and would
        // go on passing if auto-wrap were forced off while painting. It is
        // here because it is the first case that breaks if the painting ever
        // stops moving the cursor explicitly.
        let (before, after) = round_trip(8, 3, b"top\x1b[3;1Hxxxxxxxx");
        assert_eq!(before.lines[2].0[7].0, 'x');
        same(&before, &after);
    }

    #[test]
    fn a_wide_character_with_no_room_is_dropped_rather_than_wrapped() {
        // Not something the emulator produces — it parks a spacer and wraps
        // the glyph — but a `Grid` arrives over the wire unchecked, and one
        // bad cell must not cost the row below it.
        // The row below is left blank on purpose: a blank row is not painted
        // at all, so nothing would come along afterwards and tidy up the half
        // of the glyph that wrapped into it.
        let mut grid = Grid::blank(4, 2);
        grid.lines[0].0[3] = Cell('字', 2, 0, color::DEFAULT, color::DEFAULT, Vec::new());

        let mut replayed = Screen::new(4, 2);
        replayed.feed(&dump(&grid));
        let after = replayed.grid();
        assert_eq!(after.lines[1], Line::blank(4), "the row below is untouched");
        assert_eq!(after.lines[0].0[3], Cell::blank(), "and the cell is empty");
    }

    #[test]
    fn a_tab_lands_where_the_tab_stops_put_it() {
        // The emulator leaves a literal tab in the cell the tab was pressed
        // in and then jumps to the next stop. Writing that cell as a tab and
        // then carrying on as if the cursor had moved one column would put
        // everything after it eight columns to the right.
        let (before, after) = round_trip(24, 1, b"ab\tcd\tef");
        assert_eq!(before.lines[0].0[2].0, '\t', "a real tab in a cell");
        assert_eq!(before.lines[0].0[8].0, 'c', "at the next stop");
        same(&before, &after);
    }

    #[test]
    fn a_styled_cell_a_tab_landed_in_keeps_its_colours() {
        // `put_tab` writes the character and nothing else, so the tab cell
        // keeps whatever style was under it. Emitting a bare tab onto a fresh
        // row would hand that cell the default style and lose a reverse-video
        // prompt segment or a coloured bar without a word.
        let (before, after) = round_trip(30, 1, b"\x1b[48;5;236m        \x1b[0m\r\t*");
        let cell = &before.lines[0].0[0];
        assert_eq!(cell.0, '\t');
        assert_eq!(cell.4, color::indexed(236), "the tab cell is really styled");
        same(&before, &after);
    }

    #[test]
    fn a_gap_of_blanks_is_skipped_rather_than_printed() {
        let (before, after) = round_trip(40, 1, b"left\x1b[30Gright");
        let bytes = dump(&before);
        assert!(
            !bytes.windows(4).any(|w| w == b"    "),
            "the gap was spelled out: {}",
            String::from_utf8_lossy(&bytes)
        );
        same(&before, &after);
    }

    #[test]
    fn a_hidden_cursor_stays_hidden() {
        let (before, after) = round_trip(10, 2, b"\x1b[?25lhi");
        assert_eq!(before.cursor, None);
        same(&before, &after);
    }

    #[test]
    fn a_cursor_at_the_ceiling_is_bytes_rather_than_a_panic() {
        // A `Grid` is deserialised off the wire, so this is daemon-supplied
        // data reaching arithmetic.
        let mut grid = Grid::blank(4, 1);
        grid.cursor = Some((u16::MAX, u16::MAX));
        let bytes = dump(&grid);
        assert!(String::from_utf8_lossy(&bytes).contains("\x1b[65535;65535H"));
    }

    #[test]
    fn the_modes_come_back() {
        let (before, after) = round_trip(10, 2, b"\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h");
        assert!(before.modes.app_cursor && before.modes.bracketed_paste);
        assert_eq!(before.modes.mouse.report, MouseReport::Drag);
        assert_eq!(before.modes.mouse.encoding, MouseEncoding::Sgr);
        same(&before, &after);
    }

    #[test]
    fn auto_wrap_is_left_exactly_as_it_was_found() {
        // A `Grid` has no field for it, so a dump that switched it back on at
        // the end would be asserting a mode it never knew.
        let grid = Grid::blank(10, 2);
        let bytes = String::from_utf8(dump(&grid)).expect("ASCII");
        assert!(
            !bytes.contains("?7h") && !bytes.contains("?7l"),
            "{bytes:?}"
        );
    }

    #[test]
    fn the_alternate_screen_comes_back_as_the_alternate_screen() {
        let (before, after) = round_trip(10, 2, b"behind\x1b[?1049hin front");
        assert!(before.modes.alt_screen);
        same(&before, &after);
        // And what the primary screen held is gone, which is the documented
        // gap rather than an accident.
        assert!(!after.lines.iter().any(|line| line
            .0
            .iter()
            .map(|c| c.0)
            .collect::<String>()
            .contains("behind")));
    }

    #[test]
    fn a_styled_blank_keeps_its_background() {
        // A coloured bar is spaces, and a dumper that trimmed trailing spaces
        // by character rather than by cell would lose it.
        let (before, after) = round_trip(10, 1, b"\x1b[41m    ");
        assert_eq!(before.lines[0].0[3].4, color::indexed(1));
        same(&before, &after);
    }
}
