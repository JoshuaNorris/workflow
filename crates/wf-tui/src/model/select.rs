//! Text highlighted in the pane with the mouse, to be copied.
//!
//! Our own rather than the host terminal's. With the mouse captured the host's
//! click-and-drag is taken away, and even given back (Shift, in Windows
//! Terminal) it runs straight across the tree beside the pane and cannot reach
//! a line that has scrolled out of view. This one stays inside the pane and
//! reaches whatever history is held.
//!
//! **Both ends are a line number and a column** (L3 D6), the same absolute
//! numbering the scroll offset uses, so a highlight stays on the text it was
//! made over while output arrives underneath it or the view is scrolled.

use crate::term::ScreenView;

/// A cell of the pane's text: an absolute line number, and a column.
pub type Point = (u64, u16);

/// One press of the left button in the pane, and where it has been dragged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Selection {
    /// Where the button went down.
    anchor: Point,
    /// Where the pointer is now, or was when the button came up.
    head: Point,
    /// Whether the pointer has left the cell it was pressed in. A press that
    /// never did is a click, and highlights nothing.
    dragged: bool,
    /// Whether the button has come back up. A finished selection has been
    /// copied, and stays highlighted until the next click or key.
    done: bool,
}

impl Selection {
    pub fn press(at: Point) -> Selection {
        Selection {
            anchor: at,
            head: at,
            dragged: false,
            done: false,
        }
    }

    /// The pointer moved with the button held. Moving back onto the cell it
    /// was pressed in still counts as dragged: one character is a selection.
    pub fn drag(&mut self, to: Point) {
        if to != self.anchor {
            self.dragged = true;
        }
        self.head = to;
    }

    pub fn finish(&mut self) {
        self.done = true;
    }

    /// Whether the button is still down.
    pub fn held(&self) -> bool {
        !self.done
    }

    pub fn dragged(&self) -> bool {
        self.dragged
    }

    pub fn done(&self) -> bool {
        self.done
    }

    /// The first and last cell highlighted, both included, in reading order.
    /// `None` until the pointer has moved.
    pub fn span(&self) -> Option<(Point, Point)> {
        self.dragged.then(|| {
            if self.anchor <= self.head {
                (self.anchor, self.head)
            } else {
                (self.head, self.anchor)
            }
        })
    }

    /// The text highlighted, as it would be read: a line per row, trailing
    /// blanks trimmed, the right half of a wide character skipped. A line not
    /// held any more is an empty one rather than a reason to copy nothing.
    pub fn text(&self, screen: &impl ScreenView) -> Option<String> {
        let ((first, from), (last, to)) = self.span()?;
        let mut lines = Vec::new();
        for line in first..=last {
            let mut text = String::new();
            if let Some(row) = screen.row(line) {
                let start = if line == first { from } else { 0 };
                let end = if line == last { to } else { u16::MAX };
                for (_, cell) in (0..=end).zip(row).skip(start as usize) {
                    if cell.width == 0 {
                        continue;
                    }
                    text.push(cell.ch);
                    text.extend(cell.combining);
                }
            }
            lines.push(text.trim_end().to_string());
        }
        Some(lines.join("\n"))
    }
}

/// Whether `at` is inside `span`, both ends included.
pub fn contains(span: (Point, Point), at: Point) -> bool {
    span.0 <= at && at <= span.1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::RemoteScreen;
    use wf_core::proto::EntityId;

    fn screen(lines: &[&str]) -> RemoteScreen {
        let mut emulator = wf_screen::Screen::new(20, lines.len() as u16);
        emulator.feed(lines.join("\r\n").as_bytes());
        let mut screen = RemoteScreen::new(20, lines.len() as u16);
        if let Some(frame) = emulator.grid().diff(None, EntityId(1)) {
            screen.apply(&frame);
        }
        screen
    }

    fn dragged(from: Point, to: Point) -> Selection {
        let mut s = Selection::press(from);
        s.drag(to);
        s
    }

    #[test]
    fn a_press_that_never_moved_highlights_nothing() {
        let s = Selection::press((0, 3));
        assert_eq!(s.span(), None);
        assert_eq!(s.text(&screen(&["hello"])), None);
    }

    #[test]
    fn one_line_is_cut_at_both_ends_inclusive() {
        let s = dragged((0, 1), (0, 3));
        assert_eq!(s.text(&screen(&["hello"])).as_deref(), Some("ell"));
    }

    #[test]
    fn dragging_backwards_reads_forwards() {
        let s = dragged((0, 3), (0, 1));
        assert_eq!(s.text(&screen(&["hello"])).as_deref(), Some("ell"));
    }

    #[test]
    fn several_lines_take_the_whole_of_the_middle_and_drop_trailing_blanks() {
        let s = dragged((0, 2), (2, 1));
        let text = s.text(&screen(&["first", "second", "third"]));
        assert_eq!(text.as_deref(), Some("rst\nsecond\nth"));
    }

    #[test]
    fn back_onto_the_starting_cell_is_one_character() {
        let mut s = dragged((0, 1), (0, 2));
        s.drag((0, 1));
        assert_eq!(s.text(&screen(&["hello"])).as_deref(), Some("e"));
    }

    #[test]
    fn a_wide_character_is_copied_once() {
        let s = dragged((0, 0), (0, 5));
        assert_eq!(s.text(&screen(&["a中b"])).as_deref(), Some("a中b"));
    }
}
