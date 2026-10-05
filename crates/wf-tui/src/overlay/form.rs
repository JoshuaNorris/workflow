//! A few lines of text, and what to do with them.
//!
//! Two things want this — "start a task here" and "say something to that
//! agent" — and they differ only in what they ask for and what they send. So
//! the overlay holds fields and a function, and neither the keymap nor `update`
//! learns anything new: what a form is *for* is decided where it is built.
//!
//! Enter submits from any field rather than moving to the next one. A prompt is
//! the common case, it is the last field, and an overlay that needs Tab-Tab-
//! Enter to send three words is one people stop using.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthChar;

use crate::input::{Key, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, width_within, Overlay, OverlayOutcome};

/// How wide a form wants to be, within reason.
const WIDTH: u16 = 64;

/// The caret, which is also what stands in for it while text is measured so it
/// wraps with the rest.
const CARET: char = '▏';

/// Cells for text once the two-cell marker is taken off the row.
fn text_width(inner: u16) -> usize {
    (inner as usize).saturating_sub(2).max(1)
}

/// `text` broken into rows of at most `width` cells, at the edge rather than
/// at a space: the row the caret is on is then always the row being typed on.
/// Always at least one row, so an empty field still has a line to type on.
fn wrap_cells(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = vec![String::new()];
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width && used > 0 {
            rows.push(String::new());
            used = 0;
        }
        if let Some(row) = rows.last_mut() {
            row.push(c);
        }
        used += w;
    }
    rows
}

/// What a form does with what was typed. `None` means there was nothing worth
/// sending, and the form closes without a word.
type Submit = dyn Fn(&[String]) -> Option<Effect>;

pub struct Field {
    pub label: String,
    pub value: String,
}

impl Field {
    pub fn new(label: impl Into<String>) -> Field {
        Field {
            label: label.into(),
            value: String::new(),
        }
    }

    /// A field that starts with something in it.
    pub fn filled(label: impl Into<String>, value: impl Into<String>) -> Field {
        Field {
            label: label.into(),
            value: value.into(),
        }
    }
}

pub struct Form {
    title: String,
    fields: Vec<Field>,
    /// Which field the keyboard is in.
    at: usize,
    submit: Box<Submit>,
}

impl Form {
    pub fn new(
        title: impl Into<String>,
        fields: Vec<Field>,
        submit: impl Fn(&[String]) -> Option<Effect> + 'static,
    ) -> Form {
        Form {
            title: title.into(),
            fields,
            at: 0,
            submit: Box::new(submit),
        }
    }

    /// The rows field `i` takes at `width` cells of text. The focused field
    /// counts its caret, because that is one more cell that can wrap.
    fn rows(&self, i: usize, width: usize) -> Vec<String> {
        let mut text = self.fields[i].value.clone();
        if i == self.at {
            text.push(CARET);
        }
        wrap_cells(&text, width)
    }

    fn values(&self) -> Vec<String> {
        self.fields.iter().map(|f| f.value.clone()).collect()
    }

    /// The field the keyboard is in. `None` only for a form with no fields,
    /// which nothing builds — but indexing a `Vec` on the strength of that is
    /// how a panic gets into a UI.
    fn field(&mut self) -> Option<&mut Field> {
        let at = self.at.min(self.fields.len().saturating_sub(1));
        self.fields.get_mut(at)
    }

    fn move_to(&mut self, delta: isize) -> OverlayOutcome {
        let last = self.fields.len().saturating_sub(1);
        self.at = self.at.saturating_add_signed(delta).min(last);
        OverlayOutcome::Consumed
    }

    fn type_in(&mut self, text: &str) -> OverlayOutcome {
        // Control characters would be invisible in the field and mean nothing
        // in it. A newline in a pasted prompt is the one that actually happens,
        // and it becomes a space: this is one line, and what is sent should be
        // what is shown.
        let clean: String = text
            .chars()
            .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
            .filter(|c| !c.is_control())
            .collect();
        if let Some(field) = self.field() {
            field.value.push_str(&clean);
        }
        OverlayOutcome::Consumed
    }
}

impl Overlay for Form {
    fn title(&self) -> &str {
        &self.title
    }

    fn on_key(&mut self, chord: KeyChord, fx: &mut Vec<Effect>) -> OverlayOutcome {
        if chord.mods.ctrl && chord.key == Key::Char('u') {
            if let Some(field) = self.field() {
                field.value.clear();
            }
            return OverlayOutcome::Consumed;
        }
        if !chord.mods.is_none() && !chord.mods.shift {
            return OverlayOutcome::Consumed;
        }
        match chord.key {
            Key::Esc => OverlayOutcome::Close,
            Key::Enter => {
                if let Some(effect) = (self.submit)(&self.values()) {
                    fx.push(effect);
                }
                OverlayOutcome::Close
            }
            Key::Tab | Key::Down => self.move_to(1),
            Key::Up => self.move_to(-1),
            Key::Backspace => {
                if let Some(field) = self.field() {
                    field.value.pop();
                }
                OverlayOutcome::Consumed
            }
            Key::Char(c) => {
                let mut buffer = [0u8; 4];
                self.type_in(c.encode_utf8(&mut buffer))
            }
            _ => OverlayOutcome::Consumed,
        }
    }

    fn on_paste(&mut self, text: &str, _fx: &mut Vec<Effect>) -> OverlayOutcome {
        self.type_in(text)
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        // A label row per field, as many rows as its text wraps to, and two
        // for the border. `draw` wraps with the same function at the same
        // width, so what is measured here is what is drawn.
        let text = text_width(width_within(screen, WIDTH).saturating_sub(2));
        let rows: usize = (0..self.fields.len())
            .map(|i| 1 + self.rows(i, text).len())
            .sum();
        centered(screen, WIDTH, (rows as u16).saturating_add(2))
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        let inner = panel(
            frame,
            area,
            theme,
            caps,
            &self.title,
            &format!("enter{sep}esc"),
        );
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let text = text_width(inner.width);
        let mut lines = Vec::new();
        // Where the focused field's last row landed, so a prompt taller than
        // the screen can scroll to the end of it rather than clip the caret.
        let mut focus_end = 0;
        for (i, field) in self.fields.iter().enumerate() {
            let here = i == self.at;
            lines.push(Line::from(Span::styled(
                field.label.clone(),
                theme.style(if here { Role::Accent } else { Role::Muted }),
            )));
            let rows = self.rows(i, text);
            let last = rows.len() - 1;
            for (n, row) in rows.into_iter().enumerate() {
                let marker = if here && n == 0 { "> " } else { "  " };
                let mut spans = vec![Span::styled(marker, theme.style(Role::Accent))];
                match row.strip_suffix(CARET).filter(|_| here && n == last) {
                    Some(typed) => {
                        spans.push(Span::styled(typed.to_string(), theme.style(Role::Text)));
                        // Not the host cursor: that belongs to the pane, and
                        // two carets on one frame is worse than none.
                        spans.push(Span::styled(
                            caps.pick(CARET, '_').to_string(),
                            theme.style(Role::Accent),
                        ));
                    }
                    None => spans.push(Span::styled(row, theme.style(Role::Text))),
                }
                lines.push(Line::from(spans));
            }
            if here {
                focus_end = lines.len();
            }
        }
        let height = inner.height as usize;
        let start = focus_end
            .saturating_sub(height)
            .min(lines.len().saturating_sub(height));
        let lines: Vec<Line> = lines.into_iter().skip(start).take(height).collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_still_one_row() {
        assert_eq!(wrap_cells("", 10), vec![String::new()]);
    }

    #[test]
    fn breaks_one_cell_past_the_edge() {
        assert_eq!(wrap_cells("abcde", 5).len(), 1);
        assert_eq!(wrap_cells("abcdef", 5), vec!["abcde", "f"]);
    }

    #[test]
    fn a_wide_glyph_moves_down_rather_than_spill() {
        assert_eq!(wrap_cells("abc中", 4), vec!["abc", "中"]);
    }

    #[test]
    fn a_one_cell_screen_does_not_loop() {
        assert_eq!(wrap_cells("abc", 1), vec!["a", "b", "c"]);
        assert_eq!(wrap_cells("中", 1), vec!["中"]);
    }

    #[test]
    fn the_box_grows_and_shrinks_with_the_text() {
        let screen = Rect::new(0, 0, 100, 40);
        let mut form = Form::new("t", vec![Field::new("what?")], |_| None);
        let short = form.size_hint(screen).height;
        assert_eq!(short, 4);
        form.type_in(&"word ".repeat(40));
        let tall = form.size_hint(screen).height;
        assert!(tall > short, "{tall} should exceed {short}");
        for _ in 0..200 {
            form.field().unwrap().value.pop();
        }
        assert_eq!(form.size_hint(screen).height, short);
    }

    #[test]
    fn the_box_stops_at_the_screen() {
        let screen = Rect::new(0, 0, 100, 10);
        let mut form = Form::new("t", vec![Field::new("what?")], |_| None);
        form.type_in(&"x".repeat(2000));
        assert_eq!(form.size_hint(screen).height, 8);
    }
}
