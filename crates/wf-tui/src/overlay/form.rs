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

use crate::input::{Key, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, Overlay, OverlayOutcome};

/// How wide a form wants to be, within reason.
const WIDTH: u16 = 64;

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
        // Two rows per field — its label and the line you type on — and two for
        // the border.
        centered(screen, WIDTH, (self.fields.len() as u16) * 2 + 2)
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
        let mut lines = Vec::new();
        for (i, field) in self.fields.iter().enumerate() {
            let here = i == self.at;
            lines.push(Line::from(Span::styled(
                field.label.clone(),
                theme.style(if here { Role::Accent } else { Role::Muted }),
            )));
            let mut spans = vec![Span::styled(
                if here { "> " } else { "  " }.to_string(),
                theme.style(Role::Accent),
            )];
            spans.push(Span::styled(field.value.clone(), theme.style(Role::Text)));
            if here {
                // A block rather than the host cursor: the real one belongs to
                // the pane, and two carets on one frame is worse than none.
                spans.push(Span::styled(
                    caps.pick('▏', '_').to_string(),
                    theme.style(Role::Accent),
                ));
            }
            lines.push(Line::from(spans));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
