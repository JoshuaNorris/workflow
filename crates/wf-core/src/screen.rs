//! A session's screen as it travels.
//!
//! The daemon holds the emulator (L1 D3) and turns it into a [`Grid`] — plain
//! rows of plain cells. What crosses the wire is a [`Frame`]: the rows that
//! changed since the last one this client was sent, plus the cursor and the
//! modes the client needs to spell keys. The client keeps its own `Grid` and
//! [`Grid::apply`]s each frame to it. Both halves live here so they are tested
//! against each other rather than against two readings of a comment.
//!
//! Scrollback does not ride along with the frames. Every line carries an
//! absolute number ([`History`]), which only ever grows, and a client that has
//! scrolled back asks for the lines it is missing by number (L3 D6). A frame
//! says where the numbering stands; history is fetched, never pushed.

use serde::{Deserialize, Serialize};

use crate::proto::EntityId;

/// SGR attributes, as bits. The same layout the client's `Attrs` uses.
pub mod attr {
    pub const BOLD: u8 = 1;
    pub const DIM: u8 = 1 << 1;
    pub const ITALIC: u8 = 1 << 2;
    pub const UNDERLINE: u8 = 1 << 3;
    pub const REVERSE: u8 = 1 << 4;
    pub const STRIKE: u8 = 1 << 5;
    pub const HIDDEN: u8 = 1 << 6;
}

/// A colour in one `u32`: the tag in the top byte, the value below it. A
/// named-field struct per cell would put three field names on the wire for
/// every character on the screen.
pub mod color {
    pub const DEFAULT: u32 = 0;
    const INDEXED: u32 = 1 << 24;
    const RGB: u32 = 2 << 24;

    pub const fn indexed(i: u8) -> u32 {
        INDEXED | i as u32
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
        RGB | (r as u32) << 16 | (g as u32) << 8 | b as u32
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Decoded {
        Default,
        Indexed(u8),
        Rgb(u8, u8, u8),
    }

    /// Anything unrecognised is the default colour, not an error: a colour is
    /// never worth dropping a frame over.
    pub const fn decode(c: u32) -> Decoded {
        match c & 0xff00_0000 {
            INDEXED => Decoded::Indexed(c as u8),
            RGB => Decoded::Rgb((c >> 16) as u8, (c >> 8) as u8, c as u8),
            _ => Decoded::Default,
        }
    }
}

/// One cell: character, width, attributes, foreground, background, combining
/// marks. A tuple so it travels as a six-element array, not a map.
///
/// The width is **authoritative** — 1, 2, or 0 for the right half of a wide
/// character. The client draws to it and never measures (L3 D3).
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Cell(pub char, pub u8, pub u8, pub u32, pub u32, pub Vec<char>);

impl Cell {
    pub fn blank() -> Cell {
        Cell(' ', 1, 0, color::DEFAULT, color::DEFAULT, Vec::new())
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Line(pub Vec<Cell>);

impl Line {
    pub fn blank(cols: u16) -> Line {
        Line(vec![Cell::blank(); cols as usize])
    }
}

/// What the child has asked of its terminal that the client has to honour:
/// how to spell arrows, whether to mark a paste, and what the wheel should do
/// — which is what the alternate screen and the mouse modes are for.
///
/// **Not everything that decides how a key is spelled is here.** There is no
/// field for the application keypad, for the kitty-keyboard flags, or for the
/// active character set, so a child using any of them is answered as if it
/// were not. Nothing has needed them yet; anything that restores a screen from
/// a `Grid` will (see `wf_screen::dump`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Modes {
    pub app_cursor: bool,
    pub bracketed_paste: bool,
    pub alt_screen: bool,
    pub mouse: MouseMode,
}

/// Which mouse events the child asked to be told about, and how it wants
/// them spelled. The wheel is reported under any of the three.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct MouseMode {
    pub report: MouseReport,
    pub encoding: MouseEncoding,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum MouseReport {
    #[default]
    Off,
    /// Mode 1000: presses and releases.
    Click,
    /// Mode 1002: those, and motion with a button held.
    Drag,
    /// Mode 1003: every motion.
    Motion,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum MouseEncoding {
    /// `ESC [ M` and three bytes, coordinates capped at 223.
    #[default]
    Legacy,
    /// Mode 1005: the same, coordinates as UTF-8.
    Utf8,
    /// Mode 1006: `ESC [ <` and decimal numbers.
    Sgr,
}

/// Where the line numbering stands. Line numbers are absolute and count every
/// line the screen has held, so a number means the same line for as long as
/// the line exists — a view anchored to one stays put while output arrives.
///
/// The live grid's rows are `top..top + rows`; history is `oldest..top`. On the
/// alternate screen there is no history, and `oldest == top`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct History {
    pub oldest: u64,
    pub top: u64,
    /// Changes when lines already numbered were rewrapped — a resize reflows
    /// them — so a client drops whatever history it kept.
    pub epoch: u32,
}

/// What changed, for one client.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub session: EntityId,
    pub cols: u16,
    pub rows: u16,
    /// `(col, row)`; `None` when the child has hidden it.
    pub cursor: Option<(u16, u16)>,
    pub modes: Modes,
    pub history: History,
    /// Changed rows, by index. Every row when the size changed.
    pub lines: Vec<(u16, Line)>,
}

/// A whole screen, on either end.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Grid {
    pub cols: u16,
    pub rows: u16,
    pub cursor: Option<(u16, u16)>,
    pub modes: Modes,
    pub history: History,
    pub lines: Vec<Line>,
}

impl Grid {
    pub fn blank(cols: u16, rows: u16) -> Grid {
        Grid {
            cols,
            rows,
            cursor: None,
            modes: Modes::default(),
            history: History::default(),
            lines: vec![Line::blank(cols); rows as usize],
        }
    }

    /// The frame that turns `prev` into `self`, or `None` when there is
    /// nothing to send. With no `prev` — a fresh attach — every row goes.
    pub fn diff(&self, prev: Option<&Grid>, session: EntityId) -> Option<Frame> {
        let same_size = prev.is_some_and(|p| p.cols == self.cols && p.rows == self.rows);
        let lines: Vec<(u16, Line)> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(i, line)| !same_size || prev.is_some_and(|p| p.lines.get(*i) != Some(line)))
            .map(|(i, line)| (i as u16, line.clone()))
            .collect();
        let unchanged = same_size
            && lines.is_empty()
            && prev.is_some_and(|p| {
                p.cursor == self.cursor && p.modes == self.modes && p.history == self.history
            });
        if unchanged {
            return None;
        }
        Some(Frame {
            session,
            cols: self.cols,
            rows: self.rows,
            cursor: self.cursor,
            modes: self.modes,
            history: self.history,
            lines,
        })
    }

    /// Bring this grid up to date with a frame. A row index past the frame's
    /// size is ignored rather than trusted.
    pub fn apply(&mut self, frame: &Frame) {
        if frame.cols != self.cols || frame.rows != self.rows {
            self.cols = frame.cols;
            self.rows = frame.rows;
            self.lines = vec![Line::blank(frame.cols); frame.rows as usize];
        }
        self.cursor = frame.cursor;
        self.modes = frame.modes;
        self.history = frame.history;
        for (i, line) in &frame.lines {
            if let Some(slot) = self.lines.get_mut(*i as usize) {
                *slot = line.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: EntityId = EntityId(7);

    fn grid_with(text: &[&str]) -> Grid {
        let cols = text.iter().map(|t| t.len()).max().unwrap_or(0) as u16;
        let mut grid = Grid::blank(cols, text.len() as u16);
        for (row, t) in text.iter().enumerate() {
            for (col, ch) in t.chars().enumerate() {
                grid.lines[row].0[col].0 = ch;
            }
        }
        grid
    }

    #[test]
    fn a_fresh_attach_sends_every_row() {
        let grid = grid_with(&["ab", "cd"]);
        let frame = grid.diff(None, S).unwrap();
        assert_eq!(frame.lines.len(), 2);
    }

    #[test]
    fn only_the_row_that_changed_is_sent() {
        let before = grid_with(&["ab", "cd"]);
        let after = grid_with(&["ab", "cx"]);
        let frame = after.diff(Some(&before), S).unwrap();
        assert_eq!(frame.lines.iter().map(|(i, _)| *i).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn nothing_changed_is_nothing_sent() {
        let grid = grid_with(&["ab"]);
        assert_eq!(grid.diff(Some(&grid.clone()), S), None);
    }

    #[test]
    fn a_moved_cursor_is_a_frame_with_no_rows() {
        let before = grid_with(&["ab"]);
        let mut after = before.clone();
        after.cursor = Some((1, 0));
        let frame = after.diff(Some(&before), S).unwrap();
        assert!(frame.lines.is_empty());
        assert_eq!(frame.cursor, Some((1, 0)));
    }

    #[test]
    fn a_resize_sends_everything_and_the_client_follows() {
        let before = grid_with(&["ab", "cd"]);
        let after = grid_with(&["abc", "def", "ghi"]);
        let frame = after.diff(Some(&before), S).unwrap();
        assert_eq!(frame.lines.len(), 3);

        let mut client = before.clone();
        client.apply(&frame);
        assert_eq!(client, after);
    }

    #[test]
    fn applying_diffs_in_order_reproduces_the_screen() {
        let a = grid_with(&["one", "two"]);
        let b = grid_with(&["one", "TWO"]);
        let mut c = grid_with(&["ONE", "TWO"]);
        c.modes.bracketed_paste = true;

        let mut client = Grid::blank(1, 1);
        let mut prev: Option<&Grid> = None;
        for next in [&a, &b, &c] {
            if let Some(frame) = next.diff(prev, S) {
                client.apply(&frame);
            }
            prev = Some(next);
        }
        assert_eq!(client, c);
    }

    #[test]
    fn new_numbering_is_a_frame_even_with_no_rows() {
        let before = grid_with(&["ab"]);
        let mut after = before.clone();
        after.history.oldest = 3;
        let frame = after.diff(Some(&before), S).unwrap();
        assert!(frame.lines.is_empty());
        let mut client = before.clone();
        client.apply(&frame);
        assert_eq!(client.history.oldest, 3);
    }

    #[test]
    fn colours_survive_the_round_trip() {
        use color::{decode, indexed, rgb, Decoded, DEFAULT};
        assert_eq!(decode(DEFAULT), Decoded::Default);
        assert_eq!(decode(indexed(0)), Decoded::Indexed(0));
        assert_eq!(decode(indexed(255)), Decoded::Indexed(255));
        assert_eq!(decode(rgb(1, 2, 3)), Decoded::Rgb(1, 2, 3));
    }
}
