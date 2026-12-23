//! `ScreenView` → ratatui cells.
//!
//! Our own rather than `tui-term` (L3 D3) for one reason above the others:
//! **the emulator's width is authoritative**. Every glyph cell is written with
//! `CellDiffOption::ForcedWidth` set to the width the emulator gave it, so
//! ratatui never re-measures pane content with `unicode-width` — which would
//! disagree on ambiguous-width and emoji, and shear the pane (X7).
//!
//! Copied from `tui-term` rather than invented: the continuation cell holds an
//! empty string, not a space, and the cursor is drawn by reversing the cell it
//! sits on so the character underneath survives. Text highlighted with the
//! mouse is drawn the same way, for the same reason.

use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, Cell, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Color as TuiColor, Modifier};
use ratatui::widgets::Widget;

use super::screen::{Attrs, CellRef, Color, ScreenView};
use crate::model::flow::Link;
use crate::model::select::{contains, Point};

pub struct ScreenWidget<'a, S> {
    screen: &'a S,
    /// Paint the cursor as a reversed cell. The host cursor is placed
    /// separately, by the view, and only when the pane has the keyboard.
    show_cursor: bool,
    /// The line number of the top row drawn; the live grid's when `None`.
    top: Option<u64>,
    /// Text highlighted with the mouse, first and last cell included, drawn
    /// reversed.
    selection: Option<(Point, Point)>,
    /// Web addresses to mark as such for the host terminal.
    links: Vec<Link>,
}

impl<'a, S: ScreenView> ScreenWidget<'a, S> {
    pub fn new(screen: &'a S) -> ScreenWidget<'a, S> {
        ScreenWidget {
            screen,
            show_cursor: true,
            top: None,
            selection: None,
            links: Vec::new(),
        }
    }

    pub fn show_cursor(mut self, show: bool) -> Self {
        self.show_cursor = show;
        self
    }

    /// Draw from line `top` down rather than from the live grid's top: the
    /// pane scrolled back. The cursor belongs to the live grid, so it is drawn
    /// only where that is what is showing.
    pub fn top(mut self, top: u64) -> Self {
        self.top = Some(top);
        self
    }

    pub fn selection(mut self, span: Option<(Point, Point)>) -> Self {
        self.selection = span;
        self
    }

    /// Addresses that run over more than one row. A host terminal finds an
    /// address by looking along a row, so one of these it would open cut off at
    /// the edge — and Windows Terminal keeps a Ctrl+click on what it finds to
    /// itself, so there is no putting that right afterwards. It takes an
    /// address it is *told* (OSC 8) over one it found. One on a single row is
    /// left for it to find: every cell carries the whole address, and that is
    /// a lot of bytes for nothing.
    pub fn links(mut self, links: Vec<Link>) -> Self {
        self.links = links;
        self
    }
}

impl<S: ScreenView> Widget for ScreenWidget<'_, S> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let (_, rows) = self.screen.grid_size();
        let live = self.screen.live_top();
        let top = self.top.unwrap_or(live);
        let cursor = self
            .screen
            .cursor()
            .filter(|_| self.show_cursor && top == live);

        for y in 0..rows.min(area.height) {
            // A line not held — history on its way — is left blank.
            let Some(row) = self.screen.row(top + y as u64) else {
                continue;
            };
            let line = top + y as u64;
            for (x, cell) in (0..area.width).zip(row) {
                let selected = self.selection.is_some_and(|s| contains(s, (line, x)));
                // Both at once cancel out, which shows the cursor's cell as
                // the one not highlighted — a cursor is still findable that way.
                let reversed = (cursor == Some((x, y))) != selected;
                put(buf, area, x, y, &cell, reversed);
            }
        }
        for (i, link) in self.links.iter().enumerate() {
            for &(line, x) in &link.cells {
                let Some(y) = line.checked_sub(top).filter(|&y| y < rows as u64) else {
                    continue;
                };
                if x < area.width && y < area.height as u64 {
                    mark(&mut buf[(area.x + x, area.y + y as u16)], i, &link.url);
                }
            }
        }
    }
}

/// Tell the host terminal this cell is part of a link. Around each cell rather
/// than around the run, because only the cells that changed are written and any
/// one of them may be written alone. The shared id is what makes them one link
/// when the pointer is over it. The width is forced already (`put`), so none
/// of this is ever measured.
fn mark(cell: &mut Cell, id: usize, url: &str) {
    let symbol = format!(
        "\x1b]8;id=wf{id};{url}\x1b\\{}\x1b]8;;\x1b\\",
        cell.symbol()
    );
    cell.set_symbol(&symbol);
}

fn put(buf: &mut Buffer, area: Rect, x: u16, y: u16, cell: &CellRef, reversed: bool) {
    let target = &mut buf[(area.x + x, area.y + y)];
    target.reset();

    let mut modifier = modifier(cell.attrs);
    if reversed {
        modifier.toggle(Modifier::REVERSED);
    }
    target.fg = tui_color(cell.fg);
    target.bg = tui_color(cell.bg);
    target.modifier = modifier;

    if cell.width == 0 {
        // The second half of a wide glyph. Empty, not a space: a space would
        // paint a cell of background over the glyph's right half.
        target.set_symbol("");
        return;
    }
    // A wide glyph whose right half would fall outside the pane is a space;
    // half a character is not a thing a terminal can draw.
    if cell.width == 2 && x + 1 >= area.width {
        target.set_symbol(" ");
        return;
    }

    let mut utf8 = [0u8; 4];
    if cell.combining.is_empty() {
        target.set_symbol(cell.ch.encode_utf8(&mut utf8));
    } else {
        let mut cluster = String::from(cell.ch);
        cluster.extend(cell.combining);
        target.set_symbol(&cluster);
    }
    let width = NonZeroU16::new(cell.width as u16).expect("width is 1 or 2 here");
    target.set_diff_option(CellDiffOption::ForcedWidth(width));
}

fn modifier(attrs: Attrs) -> Modifier {
    let mut out = Modifier::empty();
    for (attr, m) in [
        (Attrs::BOLD, Modifier::BOLD),
        (Attrs::DIM, Modifier::DIM),
        (Attrs::ITALIC, Modifier::ITALIC),
        (Attrs::UNDERLINE, Modifier::UNDERLINED),
        (Attrs::REVERSE, Modifier::REVERSED),
        (Attrs::STRIKE, Modifier::CROSSED_OUT),
        (Attrs::HIDDEN, Modifier::HIDDEN),
    ] {
        if attrs.contains(attr) {
            out.insert(m);
        }
    }
    out
}

fn tui_color(c: Color) -> TuiColor {
    match c {
        Color::Default => TuiColor::Reset,
        Color::Indexed(i) => TuiColor::Indexed(i),
        Color::Rgb(r, g, b) => TuiColor::Rgb(r, g, b),
    }
}
