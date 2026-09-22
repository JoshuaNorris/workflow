//! A screen parsed in this process, from a PTY this process owns.
//!
//! **Scaffolding.** Layer 1 puts the authoritative screen next to the PTY in the
//! host (L1 D3), and when it does this file goes. It exists so the pane can be
//! built and watched before Layer 1 does — and it uses `alacritty_terminal`,
//! Layer 1's chosen emulator, rather than the `vt100` the UI plan first named,
//! because published `vt100` cannot serve this seam at all (no API to read a
//! scrollback row; L1 D1). So what is learned here about the emulator carries
//! over, even though the file does not.
//!
//! Two things it must do that are easy to miss:
//!
//! * **Answer the child.** ConPTY asks where the cursor is at startup and
//!   blocks until something answers (L1 D0); shells ask for device attributes.
//!   The emulator writes those answers as events, and they are collected here
//!   for the loop to send back through the PTY.
//! * **Never move its own viewport.** Scrolling is the view's business (D6);
//!   the emulator's display offset stays at zero and rows are read directly.

use std::cell::RefCell;
use std::rc::Rc;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Row};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{self, NamedColor, Processor};
use alacritty_terminal::Term;

use super::keys::InputModes;
use super::screen::{Attrs, CellRef, Color, ScreenView};

/// Scrollback kept by the scaffold. Nothing reads it until M3.6.
const HISTORY: usize = 10_000;

pub struct LocalScreen {
    term: Term<Replies>,
    parser: Processor,
    replies: Rc<RefCell<Vec<u8>>>,
}

impl LocalScreen {
    pub fn new(cols: u16, rows: u16) -> LocalScreen {
        let replies = Rc::new(RefCell::new(Vec::new()));
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        let term = Term::new(config, &Size::new(cols, rows), Replies(replies.clone()));
        LocalScreen {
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
        std::mem::take(&mut *self.replies.borrow_mut())
    }

    /// What the child has asked of its input, which is how its keys and
    /// pastes have to be spelled.
    pub fn input_modes(&self) -> InputModes {
        let mode = self.term.mode();
        InputModes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        }
    }

    /// Whether the child has switched to the alternate screen. Nothing asks yet;
    /// the wheel policy at M3.6 is the first thing that will.
    pub fn alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }
}

impl ScreenView for LocalScreen {
    type Row<'a> = Cells<'a>;

    fn grid_size(&self) -> (u16, u16) {
        let grid = self.term.grid();
        (grid.columns() as u16, grid.screen_lines() as u16)
    }

    fn history_len(&self) -> u64 {
        self.term.grid().total_lines() as u64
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

    fn row(&self, line: u64) -> Option<Cells<'_>> {
        let grid = self.term.grid();
        if line >= grid.total_lines() as u64 {
            return None;
        }
        // alacritty numbers the live grid from 0 and scrollback negatively.
        let index = line as i64 - grid.history_size() as i64;
        Some(Cells {
            row: &grid[Line(index as i32)],
            col: 0,
            cols: grid.columns(),
        })
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(Size::new(cols, rows));
    }
}

pub struct Cells<'a> {
    row: &'a Row<Cell>,
    col: usize,
    cols: usize,
}

impl<'a> Iterator for Cells<'a> {
    type Item = CellRef<'a>;

    fn next(&mut self) -> Option<CellRef<'a>> {
        if self.col >= self.cols {
            return None;
        }
        let cell = &self.row[Column(self.col)];
        self.col += 1;
        Some(cell_ref(cell))
    }
}

fn cell_ref(cell: &Cell) -> CellRef<'_> {
    let flags = cell.flags;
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
        cell.c
    };
    CellRef {
        ch,
        combining: cell.zerowidth().unwrap_or(&[]),
        fg: color(cell.fg),
        bg: color(cell.bg),
        attrs: attrs(flags),
        width,
    }
}

fn attrs(flags: Flags) -> Attrs {
    let mut out = Attrs::default();
    for (flag, attr) in [
        (Flags::BOLD, Attrs::BOLD),
        (Flags::DIM, Attrs::DIM),
        (Flags::ITALIC, Attrs::ITALIC),
        (Flags::INVERSE, Attrs::REVERSE),
        (Flags::STRIKEOUT, Attrs::STRIKE),
        (Flags::HIDDEN, Attrs::HIDDEN),
    ] {
        if flags.contains(flag) {
            out.insert(attr);
        }
    }
    if flags.intersects(Flags::ALL_UNDERLINES) {
        out.insert(Attrs::UNDERLINE);
    }
    out
}

/// Named colours become palette indices, so the host terminal's own palette
/// renders them — the child asked for "red", not for an RGB value.
fn color(c: ansi::Color) -> Color {
    match c {
        ansi::Color::Spec(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
        ansi::Color::Indexed(i) => Color::Indexed(i),
        ansi::Color::Named(named) => named_color(named),
    }
}

fn named_color(named: NamedColor) -> Color {
    let index = named as usize;
    if index < 16 {
        return Color::Indexed(index as u8);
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
        _ => return Color::Default,
    };
    Color::Indexed(base)
}

/// Collects the answers the emulator wants sent back to the child. Everything
/// else it reports — title, bell, clipboard — is dropped until something wants
/// it.
struct Replies(Rc<RefCell<Vec<u8>>>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(text) = event {
            self.0.borrow_mut().extend_from_slice(text.as_bytes());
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
