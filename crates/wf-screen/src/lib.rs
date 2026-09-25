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
//! * **Say when the child is busy.** `OSC 9;4` is the only signal that survives
//!   a person cancelling a turn, and the emulator drops it, so [`progress`]
//!   scans it out of the bytes on their way past.
//! * **Never move its own viewport.** Scrolling is the client's business; rows
//!   are read directly, the display offset stays at zero.
//! * **Number every line** (L3 D6). alacritty indexes history from the live
//!   grid upward, so a line's index changes with every line of output, and it
//!   does not count what it drops off the far end. So it is given a little more
//!   room than [`HISTORY`] and trimmed back after every [`CHUNK`] of input:
//!   what the trim drops is counted, and the count is where numbering starts.
//! * **Give the screen back as bytes.** [`dump`] is the other direction — a
//!   `Grid` turned into the VT bytes that would draw it — which the emulator
//!   does not provide and R2 will need. It has no caller yet; [`dump`] says
//!   what it carries and what it does not.

mod dump;
mod progress;

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line as Row};
use alacritty_terminal::term::cell::{Cell as TermCell, Flags};
use alacritty_terminal::term::{Config, TermMode};
use alacritty_terminal::vte::ansi::{self, NamedColor, Processor};
use alacritty_terminal::Term;

pub use dump::dump;
pub use progress::Progress;

use wf_core::screen::{
    attr, color, Cell, Grid, History, Line, Modes, MouseEncoding, MouseMode, MouseReport,
};

/// Lines of scrollback kept.
pub const HISTORY: usize = 10_000;

/// Input is fed at most this many bytes at a time, and history trimmed after
/// each. A byte scrolls at most one line in anything but a pathological run of
/// scroll-up sequences, so [`SLACK`] of this size is never outrun.
const CHUNK: usize = 1024;
const SLACK: usize = CHUNK;

pub struct Screen {
    term: Term<Replies>,
    parser: Processor,
    /// Busy or not, scanned out of the same bytes (L4 wants it; L1 owns it).
    progress: Progress,
    replies: Arc<Mutex<Vec<u8>>>,
    /// Lines dropped off the far end of history, ever: the number of the
    /// oldest line still held.
    dropped: u64,
    /// History held by the primary screen at the last count. The alternate
    /// screen has none of its own, so this stands still while it is up.
    held: usize,
    epoch: u32,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Screen {
        let replies = Arc::new(Mutex::new(Vec::new()));
        let config = Config {
            scrolling_history: HISTORY + SLACK,
            ..Config::default()
        };
        let term = Term::new(config, &Size::new(cols, rows), Replies(replies.clone()));
        Screen {
            term,
            parser: Processor::new(),
            progress: Progress::default(),
            replies,
            dropped: 0,
            held: 0,
            epoch: 0,
        }
    }

    /// Bytes from the child.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.progress.feed(bytes);
        for chunk in bytes.chunks(CHUNK) {
            self.parser.advance(&mut self.term, chunk);
            self.count();
        }
    }

    /// Whether the child has said anything about being busy since this was last
    /// asked. `Some(false)` is the one that matters: with no hook of any kind
    /// for a cancelled turn, this is how a stuck dot goes out — for a harness
    /// that says so, which Claude Code does not (see [`progress`], T11).
    pub fn progress(&mut self) -> Option<bool> {
        self.progress.take()
    }

    /// Keep the numbering true after some input: trim history back to
    /// [`HISTORY`], and count what went — by the trim, or by the child
    /// clearing its scrollback, which shrinks it just the same.
    fn count(&mut self) {
        if self.alt_screen() {
            return;
        }
        let held = self.term.grid().history_size();
        if held < self.held {
            self.dropped += (self.held - held) as u64;
        }
        if held > HISTORY {
            self.dropped += (held - HISTORY) as u64;
            let grid = self.term.grid_mut();
            grid.update_history(HISTORY);
            grid.update_history(HISTORY + SLACK);
        }
        self.held = held.min(HISTORY);
    }

    fn alt_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Where the numbering stands.
    pub fn history(&self) -> History {
        let top = self.dropped + self.held as u64;
        let oldest = if self.alt_screen() { top } else { self.dropped };
        History {
            oldest,
            top,
            epoch: self.epoch,
        }
    }

    /// Up to `count` lines of history from line number `from`: the number of
    /// the first line returned, and the lines. None on the alternate screen,
    /// and none for lines gone or not yet in history.
    pub fn scrollback(&self, from: u64, count: usize) -> (u64, Vec<Line>) {
        let History { oldest, top, .. } = self.history();
        let from = from.max(oldest);
        let end = from.saturating_add(count as u64).min(top);
        let grid = self.term.grid();
        let cols = grid.columns();
        let lines = (from..end)
            .map(|n| {
                // alacritty's history runs upward from the live grid: the line
                // just above it is -1.
                let row = &grid[Row(-((top - n) as i32))];
                Line((0..cols).map(|x| cell(&row[Column(x)])).collect())
            })
            .collect();
        (from, lines)
    }

    /// What the emulator wants written back to the child, in order. Empty most
    /// of the time; a cursor report or a device-attributes answer otherwise.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut *self.replies.lock().expect("replies lock"))
    }

    /// A resize reflows history, so lines keep their places in the count but
    /// not their contents: a new epoch tells clients to fetch them again.
    pub fn resize(&mut self, cols: u16, rows: u16) {
        if self.size() == (cols.max(2), rows.max(1)) {
            return;
        }
        self.term.resize(Size::new(cols, rows));
        if !self.alt_screen() {
            self.held = self.term.grid().history_size().min(HISTORY);
        }
        self.epoch = self.epoch.wrapping_add(1);
    }

    pub fn size(&self) -> (u16, u16) {
        let grid = self.term.grid();
        (grid.columns() as u16, grid.screen_lines() as u16)
    }

    /// Whether the program has asked for pastes to be marked (mode 2004).
    /// A terminal only brackets a paste for a program that asked; a shell
    /// that never did gets the raw text, and would otherwise be handed the
    /// marker as the first word of its command line.
    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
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
            history: self.history(),
            lines,
        }
    }

    fn modes(&self) -> Modes {
        let mode = self.term.mode();
        Modes {
            app_cursor: mode.contains(TermMode::APP_CURSOR),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
            alt_screen: mode.contains(TermMode::ALT_SCREEN),
            mouse: mouse(*mode),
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

fn mouse(mode: TermMode) -> MouseMode {
    let report = if mode.contains(TermMode::MOUSE_MOTION) {
        MouseReport::Motion
    } else if mode.contains(TermMode::MOUSE_DRAG) {
        MouseReport::Drag
    } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        MouseReport::Click
    } else {
        MouseReport::Off
    };
    let encoding = if mode.contains(TermMode::SGR_MOUSE) {
        MouseEncoding::Sgr
    } else if mode.contains(TermMode::UTF8_MOUSE) {
        MouseEncoding::Utf8
    } else {
        MouseEncoding::Legacy
    };
    MouseMode { report, encoding }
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

    fn numbered(n: usize) -> Vec<u8> {
        (0..n)
            .map(|i| format!("{i}\r\n"))
            .collect::<String>()
            .into_bytes()
    }

    fn line_text(line: &Line) -> String {
        let text: String = line.0.iter().map(|c| c.0).collect();
        text.trim_end().to_string()
    }

    #[test]
    fn lines_that_scroll_off_are_numbered_from_zero() {
        let mut screen = Screen::new(10, 3);
        screen.feed(&numbered(5));
        // Five lines and the empty one the cursor sits on: three scrolled off.
        let history = screen.history();
        assert_eq!((history.oldest, history.top), (0, 3));
        let (from, got) = screen.scrollback(0, 10);
        assert_eq!(from, 0);
        let got: Vec<String> = got.iter().map(line_text).collect();
        assert_eq!(got, ["0", "1", "2"]);
    }

    #[test]
    fn a_line_keeps_its_number_once_history_is_full() {
        let mut screen = Screen::new(10, 2);
        screen.feed(&numbered(HISTORY + 2500));
        let history = screen.history();
        assert_eq!(history.top - history.oldest, HISTORY as u64, "trimmed");
        // Line n printed the text n, whatever has been dropped since.
        for n in [history.oldest, history.oldest + 17, history.top - 1] {
            let (_, got) = screen.scrollback(n, 1);
            assert_eq!(line_text(&got[0]), n.to_string());
        }
        let (from, _) = screen.scrollback(0, 1);
        assert_eq!(from, history.oldest, "a line that is gone is not returned");
    }

    #[test]
    fn clearing_scrollback_does_not_reuse_numbers() {
        let mut screen = Screen::new(10, 2);
        screen.feed(&numbered(5));
        let before = screen.history();
        screen.feed(b"\x1b[3J");
        let after = screen.history();
        assert_eq!(after.top, before.top, "the live grid keeps its numbers");
        assert_eq!(after.oldest, after.top, "and nothing is held above it");
    }

    #[test]
    fn the_alternate_screen_has_no_history_and_keeps_the_count() {
        let mut screen = Screen::new(10, 2);
        screen.feed(&numbered(5));
        let before = screen.history();
        screen.feed(b"\x1b[?1049h");
        screen.feed(&numbered(5));
        let alt = screen.history();
        assert_eq!(alt.oldest, alt.top);
        screen.feed(b"\x1b[?1049l");
        assert_eq!(screen.history(), before, "the primary's history is back");
    }

    #[test]
    fn a_resize_starts_a_new_epoch() {
        let mut screen = Screen::new(10, 2);
        let epoch = screen.history().epoch;
        screen.resize(12, 2);
        assert_eq!(screen.history().epoch, epoch.wrapping_add(1));
        screen.resize(12, 2);
        assert_eq!(
            screen.history().epoch,
            epoch.wrapping_add(1),
            "only a real change"
        );
    }

    #[test]
    fn the_mouse_modes_a_child_asks_for_are_reported() {
        let mut screen = Screen::new(10, 2);
        assert_eq!(screen.grid().modes.mouse.report, MouseReport::Off);
        screen.feed(b"\x1b[?1002h\x1b[?1006h");
        let mouse = screen.grid().modes.mouse;
        assert_eq!(mouse.report, MouseReport::Drag);
        assert_eq!(mouse.encoding, MouseEncoding::Sgr);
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
