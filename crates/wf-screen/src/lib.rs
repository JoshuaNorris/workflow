//! A session's screen: bytes from the child in, a [`Grid`] out.
//!
//! This is the thin start of Layer 1's `Screen` (L1 M1.3), pulled forward by
//! M3.5 because the emulator now runs where the PTY is — in the daemon — and
//! the TUI only ever draws a `Grid` it is sent (L1 D3). It began life in the
//! TUI as M3.3's `term/local.rs`, and what was learned there carries over
//! unchanged: `alacritty_terminal`, because published `vt100` cannot read a
//! scrollback row (L1 D1); the cell flags that mark wide characters; the
//! colour mapping.
//!
//! Two jobs that are easy to miss:
//!
//! * **Answer the child.** ConPTY asks where the cursor is at startup and
//!   blocks until something answers (L1 D0); shells ask for device attributes.
//!   The emulator writes those answers as events, collected here for whoever
//!   owns the PTY to write back — next to the PTY, whether or not anyone is
//!   watching. That is the reason the emulator moved to the daemon.
//! * **Never move its own viewport.** Scrolling is the client's business; rows
//!   are read directly, the display offset stays at zero.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line as Row};
use alacritty_terminal::term::cell::{Cell as TermCell, Flags};
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{self, NamedColor, Processor};
use alacritty_terminal::Term;

use wf_core::screen::{attr, color, Cell, Grid, Line, Modes};

/// Scrollback kept. Nothing reads it until M3.6.
const HISTORY: usize = 10_000;

pub struct Screen {
    term: Term<Replies>,
    parser: Processor,
    replies: Arc<Mutex<Vec<u8>>>,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        let replies = Arc::new(Mutex::new(Vec::new()));
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        let term = Term::new(config, &Size::new(cols, rows), Replies(replies.clone()));
        Screen {
            term,
            parser: Processor::new(),
            replies,
        }
    }

    /// Bytes from the child.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// What the emulator wants written back to the child, in order. Empty most
    /// of the time; a cursor report or a device-attributes answer otherwise.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut *self.replies.lock().expect("replies lock"))
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(Size::new(cols, rows));
    }

    pub fn size(&self) -> (u16, u16) {
        let grid = self.term.grid();
        (grid.columns() as u16, grid.screen_lines() as u16)
    }

    /// The live grid, as it would travel.
    pub fn grid(&self) -> Grid {
        let grid = self.term.grid();
        let (cols, rows) = self.size();
        let lines = (0..rows as i32)
            .map(|y| {
                let row = &grid[Row(y)];
                Line((0..cols as usize).map(|x| cell(&row[Column(x)])).collect())
            })
            .collect();
        Grid {
            cols,
            rows,
            cursor: self.cursor(),
            modes: self.modes(),
            lines,
        }
    }

    fn modes(&self) -> Modes {
        let mode = self.term.mode();
        Modes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
        }
    }

    fn cursor(&self) -> Option<(u16, u16)> {
        if !self.term.mode().contains(TermMode::SHOW_CURSOR) {
            return None;
        }
        let grid = self.term.grid();
        let point = grid.cursor.point;
        let mut col = point.column.0;
        // On the second half of a wide character the cursor belongs to the
        // glyph, which is where every terminal draws it.
        if col > 0 && grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) {
            col -= 1;
        }
        Some((col as u16, point.line.0.max(0) as u16))
    }
}

fn cell(c: &TermCell) -> Cell {
    let flags = c.flags;
    let width = if flags.contains(Flags::WIDE_CHAR_SPACER) {
        0
    } else if flags.contains(Flags::WIDE_CHAR) {
        2
    } else {
        1
    };
    // The placeholder alacritty leaves at the end of a line when a wide
    // character had to wrap: it is blank, one column, and holds nothing.
    let ch = if flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
        ' '
    } else {
        c.c
    };
    let combining = c.zerowidth().map(<[char]>::to_vec).unwrap_or_default();
    Cell(
        ch,
        width,
        attrs(flags),
        colour(c.fg),
        colour(c.bg),
        combining,
    )
}

fn attrs(flags: Flags) -> u8 {
    let mut out = 0;
    for (flag, bit) in [
        (Flags::BOLD, attr::BOLD),
        (Flags::DIM, attr::DIM),
        (Flags::ITALIC, attr::ITALIC),
        (Flags::INVERSE, attr::REVERSE),
        (Flags::STRIKEOUT, attr::STRIKE),
        (Flags::HIDDEN, attr::HIDDEN),
    ] {
        if flags.contains(flag) {
            out |= bit;
        }
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        out |= attr::UNDERLINE;
    }
    out
}

/// Named colours become palette indices, so the host terminal's own palette
/// renders them — the child asked for "red", not for an RGB value.
fn colour(c: ansi::Color) -> u32 {
    match c {
        ansi::Color::Spec(rgb) => color::rgb(rgb.r, rgb.g, rgb.b),
        ansi::Color::Indexed(i) => color::indexed(i),
        ansi::Color::Named(named) => named_colour(named),
    }
}

fn named_colour(named: NamedColor) -> u32 {
    let index = named as usize;
    if index < 16 {
        return color::indexed(index as u8);
    }
    // The dim variants are the base colour with the DIM attribute, which the
    // cell already carries.
    use NamedColor::*;
    let base = match named {
        DimBlack => 0,
        DimRed => 1,
        DimGreen => 2,
        DimYellow => 3,
        DimBlue => 4,
        DimMagenta => 5,
        DimCyan => 6,
        DimWhite => 7,
        _ => return color::DEFAULT,
    };
    color::indexed(base)
}

/// Collects the answers the emulator wants sent back to the child. Everything
/// else it reports — title, bell, clipboard — is dropped until something wants
/// it.
struct Replies(Arc<Mutex<Vec<u8>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(text) = event {
            if let Ok(mut out) = self.0.lock() {
                out.extend_from_slice(text.as_bytes());
            }
        }
    }
}

struct Size {
    cols: usize,
    rows: usize,
}

impl Size {
    /// alacritty asserts a grid of at least one cell; a collapsed pane must
    /// not become a panic.
    fn new(cols: u16, rows: u16) -> Size {
        Size {
            cols: cols.max(2) as usize,
            rows: rows.max(1) as usize,
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(grid: &Grid, row: usize) -> String {
        grid.lines[row].0.iter().map(|c| c.0).collect()
    }

    #[test]
    fn printed_text_lands_in_the_grid() {
        let mut screen = Screen::new(10, 2);
        screen.feed(b"hi\r\nthere");
        let grid = screen.grid();
        assert_eq!(text(&grid, 0).trim_end(), "hi");
        assert_eq!(text(&grid, 1).trim_end(), "there");
        assert_eq!(grid.cursor, Some((5, 1)));
    }

    #[test]
    fn the_cursor_query_is_answered() {
        let mut screen = Screen::new(10, 2);
        screen.feed(b"ab\x1b[6n");
        assert_eq!(screen.take_replies(), b"\x1b[1;3R");
        assert!(screen.take_replies().is_empty(), "answered once");
    }

    #[test]
    fn a_wide_character_is_two_cells_and_the_second_is_empty() {
        let mut screen = Screen::new(6, 1);
        screen.feed("字x".as_bytes());
        let line = &screen.grid().lines[0];
        assert_eq!((line.0[0].0, line.0[0].1), ('字', 2));
        assert_eq!(line.0[1].1, 0);
        assert_eq!(line.0[2].0, 'x');
    }

    #[test]
    fn the_modes_a_child_asks_for_are_reported() {
        let mut screen = Screen::new(10, 2);
        screen.feed(b"\x1b[?1h\x1b[?2004h");
        let modes = screen.grid().modes;
        assert!(modes.app_cursor && modes.bracketed_paste);
    }

    #[test]
    fn colours_and_attributes_travel() {
        let mut screen = Screen::new(10, 1);
        screen.feed(b"\x1b[1;31;48;2;1;2;3mX");
        let c = &screen.grid().lines[0].0[0];
        assert_eq!(c.2 & attr::BOLD, attr::BOLD);
        assert_eq!(c.3, color::indexed(1));
        assert_eq!(c.4, color::rgb(1, 2, 3));
    }
}
