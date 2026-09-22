//! The Layer-1 seam: what the pane may ask of a screen, and nothing more.
//!
//! Layer 3 owns this trait and Layer 1 implements it. The widget is generic
//! over it, so what is behind it — since M3.5 a copy of the screen the daemon
//! sends, in `term/remote.rs` — is a type parameter, not a dependency of
//! anything under `view/`.
//!
//! **Deliberately not here:** a `Rect`, a `Theme`, a ratatui colour, or a scroll
//! offset. The screen never learns how it is being looked at (L3 D6): the pane
//! holds the line number it is scrolled to, and asks for rows by number.

pub use wf_core::screen::{MouseEncoding, MouseMode, MouseReport};

/// A colour as the child asked for it. Resolved to a terminal colour at draw
/// time, so the seam carries no rendering library's types.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Color {
    /// The host terminal's own foreground or background, whichever this is.
    Default,
    /// One of the 256 palette entries; 0–15 are the ANSI colours.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// SGR attributes, as a small set of bits.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Attrs(u8);

impl Attrs {
    pub const NONE: Attrs = Attrs(0);
    pub const BOLD: Attrs = Attrs(1);
    pub const DIM: Attrs = Attrs(1 << 1);
    pub const ITALIC: Attrs = Attrs(1 << 2);
    pub const UNDERLINE: Attrs = Attrs(1 << 3);
    pub const REVERSE: Attrs = Attrs(1 << 4);
    pub const STRIKE: Attrs = Attrs(1 << 5);
    pub const HIDDEN: Attrs = Attrs(1 << 6);

    /// From the wire's bits, which share this layout by construction.
    pub const fn from_bits(bits: u8) -> Attrs {
        Attrs(bits)
    }

    pub fn contains(self, other: Attrs) -> bool {
        self.0 & other.0 == other.0
    }

    pub fn insert(&mut self, other: Attrs) {
        self.0 |= other.0;
    }
}

/// One cell, by value.
///
/// The grapheme is a base character plus any combining marks rather than the
/// plan's `&str`: that is how the emulators we would consider store it, and a
/// `&str` would force one to materialise a string per cell to lend us.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CellRef<'a> {
    pub ch: char,
    pub combining: &'a [char],
    pub fg: Color,
    pub bg: Color,
    pub attrs: Attrs,
    /// 1, 2, or 0 for the continuation half of a wide character.
    /// **Authoritative** — the child laid its output out to this width, and the
    /// pane shears if anything re-measures it (L3 D3).
    pub width: u8,
}

pub trait ScreenView {
    /// A row's cells, left to right, exactly `grid_size().0` of them.
    type Row<'a>: Iterator<Item = CellRef<'a>>
    where
        Self: 'a;

    /// Columns and rows of the live grid.
    fn grid_size(&self) -> (u16, u16);

    /// The line number of the oldest line of history still held. Line numbers
    /// are absolute and only grow (D6): a number names the same line for as
    /// long as the line exists.
    fn oldest(&self) -> u64;

    /// The line number of the live grid's top row. History is
    /// `oldest()..live_top()`; the live grid is the `rows` lines from here.
    fn live_top(&self) -> u64;

    /// Grid coordinates, `(col, row)`; `None` when the child has hidden it.
    fn cursor(&self) -> Option<(u16, u16)>;

    /// A row by its line number. `None` for a line not held — gone, not yet
    /// written, or history that has not arrived yet.
    fn row(&self, line: u64) -> Option<Self::Row<'_>>;

    /// The one way Layer 3 changes a screen.
    fn resize(&mut self, cols: u16, rows: u16);

    /// Whether the child is on the alternate screen, which has no history.
    fn alt_screen(&self) -> bool;

    /// Which mouse events the child asked for, and in what spelling.
    fn mouse_mode(&self) -> MouseMode;
}
