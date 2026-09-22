//! A session's screen, as the daemon last sent it.
//!
//! The daemon owns the emulator and sends frames of changed rows; this keeps
//! the grid they build up and serves it through `ScreenView`, so the widget
//! draws it exactly as it drew M3.3's local screen.
//!
//! Two sizes, on purpose. `grid_size` is the size the pane *wants* — what the
//! frame last measured, set by `resize`. The grid is whatever size the daemon
//! last sent, which lags behind a resize by a round trip. Reporting the grid's
//! size instead would make the loop think the pane had shrunk back and ask the
//! child to resize again, forever. Until the daemon catches up, rows are cut or
//! padded with blanks to the wanted width.
//!
//! The live grid only: `history_len` is the height. Scrollback travels at M3.6.

use wf_core::screen::{color, Cell, Frame, Grid, Line};

use super::keys::InputModes;
use super::screen::{Attrs, CellRef, Color, ScreenView};

pub struct RemoteScreen {
    grid: Grid,
    want: (u16, u16),
}

impl RemoteScreen {
    /// Blank, at the size the pane wants.
    pub fn new(cols: u16, rows: u16) -> RemoteScreen {
        RemoteScreen {
            grid: Grid::blank(cols, rows),
            want: (cols, rows),
        }
    }

    pub fn apply(&mut self, frame: &Frame) {
        self.grid.apply(frame);
    }

    /// What the child has asked of its input, which is how its keys and
    /// pastes have to be spelled. As of the last frame — the daemon sends a
    /// frame whenever they change.
    pub fn input_modes(&self) -> InputModes {
        InputModes {
            app_cursor: self.grid.modes.app_cursor,
            bracketed_paste: self.grid.modes.bracketed_paste,
        }
    }

    /// Nothing asks yet; the wheel policy at M3.6 is the first thing that will.
    pub fn alt_screen(&self) -> bool {
        self.grid.modes.alt_screen
    }
}

impl ScreenView for RemoteScreen {
    type Row<'a> = Cells<'a>;

    fn grid_size(&self) -> (u16, u16) {
        self.want
    }

    fn history_len(&self) -> u64 {
        self.want.1 as u64
    }

    fn cursor(&self) -> Option<(u16, u16)> {
        let (cols, rows) = self.want;
        self.grid.cursor.filter(|&(x, y)| x < cols && y < rows)
    }

    fn row(&self, line: u64) -> Option<Cells<'_>> {
        if line >= self.want.1 as u64 {
            return None;
        }
        Some(Cells {
            line: self.grid.lines.get(line as usize),
            col: 0,
            cols: self.want.0 as usize,
        })
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.want = (cols, rows);
    }
}

pub struct Cells<'a> {
    /// `None` for a row the daemon has not sent at this height yet.
    line: Option<&'a Line>,
    col: usize,
    cols: usize,
}

impl<'a> Iterator for Cells<'a> {
    type Item = CellRef<'a>;

    fn next(&mut self) -> Option<CellRef<'a>> {
        if self.col >= self.cols {
            return None;
        }
        let cell = self.line.and_then(|l| l.0.get(self.col));
        self.col += 1;
        Some(cell.map_or(BLANK, cell_ref))
    }
}

const BLANK: CellRef<'static> = CellRef {
    ch: ' ',
    combining: &[],
    fg: Color::Default,
    bg: Color::Default,
    attrs: Attrs::NONE,
    width: 1,
};

fn cell_ref(cell: &Cell) -> CellRef<'_> {
    let Cell(ch, width, attrs, fg, bg, combining) = cell;
    CellRef {
        ch: *ch,
        combining,
        fg: colour(*fg),
        bg: colour(*bg),
        attrs: Attrs::from_bits(*attrs),
        width: *width,
    }
}

fn colour(c: u32) -> Color {
    match color::decode(c) {
        color::Decoded::Default => Color::Default,
        color::Decoded::Indexed(i) => Color::Indexed(i),
        color::Decoded::Rgb(r, g, b) => Color::Rgb(r, g, b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_core::proto::EntityId;
    use wf_core::screen::attr;

    fn frame_of(text: &str, cols: u16) -> Frame {
        let mut grid = Grid::blank(cols, 1);
        for (i, ch) in text.chars().enumerate() {
            grid.lines[0].0[i].0 = ch;
        }
        grid.cursor = Some((text.len() as u16, 0));
        grid.diff(None, EntityId(1)).unwrap()
    }

    fn text(screen: &RemoteScreen) -> String {
        screen.row(0).unwrap().map(|c| c.ch).collect()
    }

    #[test]
    fn a_frame_shows_through_the_seam() {
        let mut screen = RemoteScreen::new(4, 1);
        screen.apply(&frame_of("ab", 4));
        assert_eq!(text(&screen), "ab  ");
        assert_eq!(screen.cursor(), Some((2, 0)));
    }

    #[test]
    fn rows_are_cut_or_padded_to_the_size_the_pane_wants() {
        let mut screen = RemoteScreen::new(4, 1);
        screen.apply(&frame_of("abcd", 4));
        screen.resize(2, 2);
        assert_eq!(text(&screen), "ab");
        assert_eq!(
            screen.grid_size(),
            (2, 2),
            "the wanted size, not the sent one"
        );
        assert_eq!(
            screen.row(1).unwrap().count(),
            2,
            "a row not yet sent is blank"
        );
        assert_eq!(
            screen.cursor(),
            None,
            "a cursor outside the pane is not drawn"
        );

        screen.resize(6, 1);
        assert_eq!(text(&screen), "abcd  ");
    }

    #[test]
    fn attribute_bits_mean_the_same_on_both_sides() {
        for (bit, ours) in [
            (attr::BOLD, Attrs::BOLD),
            (attr::DIM, Attrs::DIM),
            (attr::ITALIC, Attrs::ITALIC),
            (attr::UNDERLINE, Attrs::UNDERLINE),
            (attr::REVERSE, Attrs::REVERSE),
            (attr::STRIKE, Attrs::STRIKE),
            (attr::HIDDEN, Attrs::HIDDEN),
        ] {
            assert_eq!(Attrs::from_bits(bit), ours);
        }
    }
}
