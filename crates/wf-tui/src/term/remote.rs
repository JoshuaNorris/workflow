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
//! History is kept only as far as it has been asked for. Frames carry where the
//! numbering stands; the lines above the live grid arrive when a pane scrolled
//! back asks for them (`update/pane.rs`), and are kept by line number. A line
//! in history never changes, so what is kept stays true — until a resize
//! rewraps it, which the daemon says with a new epoch, and everything kept is
//! dropped.

use std::collections::BTreeMap;

use wf_core::screen::{color, Cell, Frame, Grid, Line};

use super::keys::InputModes;
use super::screen::{Attrs, CellRef, Color, MouseMode, ScreenView};

pub struct RemoteScreen {
    grid: Grid,
    want: (u16, u16),
    /// History lines that have arrived, by line number.
    history: BTreeMap<u64, Line>,
}

impl RemoteScreen {
    /// Blank, at the size the pane wants.
    pub fn new(cols: u16, rows: u16) -> RemoteScreen {
        RemoteScreen {
            grid: Grid::blank(cols, rows),
            want: (cols, rows),
            history: BTreeMap::new(),
        }
    }

    pub fn apply(&mut self, frame: &Frame) {
        if frame.history.epoch != self.grid.history.epoch {
            self.history.clear();
        }
        self.grid.apply(frame);
        // What has fallen off the far end, or been cleared, is gone.
        self.history = self.history.split_off(&self.grid.history.oldest);
    }

    /// History the daemon sent: `lines[0]` is line `from`. Ignored when it was
    /// numbered before a resize, and kept only where it is still history.
    pub fn receive(&mut self, epoch: u32, from: u64, lines: Vec<Line>) {
        if epoch != self.grid.history.epoch {
            return;
        }
        let (oldest, top) = (self.oldest(), self.live_top());
        for (n, line) in (from..).zip(lines) {
            if (oldest..top).contains(&n) {
                self.history.insert(n, line);
            }
        }
    }

    /// The first and last line of history in `from..to` that has not arrived,
    /// or `None` when all of it has.
    pub fn missing(&self, from: u64, to: u64) -> Option<(u64, u64)> {
        let from = from.max(self.oldest());
        let to = to.min(self.live_top());
        let absent = |n: &u64| !self.history.contains_key(n);
        let first = (from..to).find(absent)?;
        let last = (first..to).rev().find(absent)?;
        Some((first, last))
    }

    /// The numbering the history is in; changes when a resize rewraps it.
    pub fn epoch(&self) -> u32 {
        self.grid.history.epoch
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
}

impl ScreenView for RemoteScreen {
    type Row<'a> = Cells<'a>;

    fn grid_size(&self) -> (u16, u16) {
        self.want
    }

    fn oldest(&self) -> u64 {
        self.grid.history.oldest
    }

    fn live_top(&self) -> u64 {
        self.grid.history.top
    }

    fn cursor(&self) -> Option<(u16, u16)> {
        let (cols, rows) = self.want;
        self.grid.cursor.filter(|&(x, y)| x < cols && y < rows)
    }

    fn row(&self, line: u64) -> Option<Cells<'_>> {
        let top = self.live_top();
        let held = if line >= top {
            let y = line - top;
            if y >= self.want.1 as u64 {
                return None;
            }
            // `None` for a row the daemon has not sent at this height yet,
            // which is drawn blank.
            self.grid.lines.get(y as usize)
        } else {
            Some(self.history.get(&line)?)
        };
        Some(Cells {
            line: held,
            col: 0,
            cols: self.want.0 as usize,
        })
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.want = (cols, rows);
    }

    fn alt_screen(&self) -> bool {
        self.grid.modes.alt_screen
    }

    fn mouse_mode(&self) -> MouseMode {
        self.grid.modes.mouse
    }
}

pub struct Cells<'a> {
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
    use wf_core::screen::{attr, History};

    fn frame_of(text: &str, cols: u16) -> Frame {
        let mut grid = Grid::blank(cols, 1);
        for (i, ch) in text.chars().enumerate() {
            grid.lines[0].0[i].0 = ch;
        }
        grid.cursor = Some((text.len() as u16, 0));
        grid.diff(None, EntityId(1)).unwrap()
    }

    fn text(screen: &RemoteScreen, line: u64) -> String {
        screen.row(line).unwrap().map(|c| c.ch).collect()
    }

    fn line_of(text: &str) -> Line {
        Line(
            text.chars()
                .map(|ch| Cell(ch, 1, 0, 0, 0, Vec::new()))
                .collect(),
        )
    }

    /// A one-row screen whose live row is line `top`, history from `oldest`.
    fn numbered(oldest: u64, top: u64, epoch: u32) -> RemoteScreen {
        let mut screen = RemoteScreen::new(4, 1);
        let mut frame = frame_of("live", 4);
        frame.history = History { oldest, top, epoch };
        screen.apply(&frame);
        screen
    }

    #[test]
    fn a_frame_shows_through_the_seam() {
        let mut screen = RemoteScreen::new(4, 1);
        screen.apply(&frame_of("ab", 4));
        assert_eq!(text(&screen, 0), "ab  ");
        assert_eq!(screen.cursor(), Some((2, 0)));
    }

    #[test]
    fn rows_are_cut_or_padded_to_the_size_the_pane_wants() {
        let mut screen = RemoteScreen::new(4, 1);
        screen.apply(&frame_of("abcd", 4));
        screen.resize(2, 2);
        assert_eq!(text(&screen, 0), "ab");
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
        assert_eq!(text(&screen, 0), "abcd  ");
    }

    #[test]
    fn history_is_there_once_it_has_arrived_and_not_before() {
        let mut screen = numbered(10, 20, 0);
        assert!(screen.row(15).is_none(), "not asked for yet");
        assert_eq!(screen.missing(12, 25), Some((12, 19)));

        screen.receive(0, 14, vec![line_of("f"), line_of("g")]);
        assert_eq!(text(&screen, 15), "g   ");
        assert_eq!(screen.missing(14, 16), None);
        assert_eq!(screen.missing(12, 25), Some((12, 19)), "either side of it");
        assert_eq!(text(&screen, 20), "live", "the live row by its number");
        assert!(screen.row(9).is_none(), "gone is gone");
    }

    #[test]
    fn history_from_another_epoch_is_not_kept() {
        let mut screen = numbered(10, 20, 1);
        screen.receive(0, 14, vec![line_of("old")]);
        assert!(screen.row(14).is_none(), "numbered before a resize");

        screen.receive(1, 14, vec![line_of("new")]);
        let mut frame = frame_of("live", 4);
        frame.history = History {
            oldest: 10,
            top: 20,
            epoch: 2,
        };
        screen.apply(&frame);
        assert!(screen.row(14).is_none(), "a new epoch drops what was kept");
    }

    #[test]
    fn history_that_falls_off_the_end_is_let_go() {
        let mut screen = numbered(10, 20, 0);
        screen.receive(0, 10, vec![line_of("a"), line_of("b")]);
        let mut frame = frame_of("live", 4);
        frame.history = History {
            oldest: 11,
            top: 21,
            epoch: 0,
        };
        screen.apply(&frame);
        assert!(screen.row(10).is_none());
        assert_eq!(text(&screen, 11), "b   ", "and the rest keeps its number");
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
