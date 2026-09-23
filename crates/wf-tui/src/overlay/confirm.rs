//! Are you sure?
//!
//! One thing in this app cannot be undone — putting a worktree away ends what
//! is running in it and removes the checkout — so one thing asks first. The
//! same overlay carries a message with no question in it, for the case where
//! the answer is "there is nothing here to do that to": a refusal the user can
//! read is better than a key that silently does nothing.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::input::{Key, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, Overlay, OverlayOutcome};

const WIDTH: u16 = 60;

pub struct Confirm {
    title: String,
    question: String,
    /// What happens on yes. `None` makes this a message with an Esc on it.
    yes: Option<Effect>,
}

impl Confirm {
    pub fn ask(title: impl Into<String>, question: impl Into<String>, yes: Effect) -> Confirm {
        Confirm {
            title: title.into(),
            question: question.into(),
            yes: Some(yes),
        }
    }

    /// Something worth saying, with nothing to decide.
    pub fn say(title: impl Into<String>, what: impl Into<String>) -> Confirm {
        Confirm {
            title: title.into(),
            question: what.into(),
            yes: None,
        }
    }

    fn answerable(&self) -> bool {
        self.yes.is_some()
    }
}

impl Overlay for Confirm {
    fn title(&self) -> &str {
        &self.title
    }

    fn on_key(&mut self, chord: KeyChord, fx: &mut Vec<Effect>) -> OverlayOutcome {
        if !chord.mods.is_none() && !chord.mods.shift {
            return OverlayOutcome::Consumed;
        }
        match chord.key {
            // Enter is *not* yes. The one destructive thing in the app should
            // need a letter typed on purpose, not the key people press to get
            // through a dialog.
            Key::Char('y') | Key::Char('Y') if self.answerable() => {
                if let Some(effect) = self.yes.take() {
                    fx.push(effect);
                }
                OverlayOutcome::Close
            }
            Key::Esc | Key::Enter | Key::Char('n') | Key::Char('N') => OverlayOutcome::Close,
            _ => OverlayOutcome::Consumed,
        }
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        // The question wraps; three lines is enough for anything this asks.
        centered(screen, WIDTH, 5)
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        let hint = if self.answerable() {
            format!("y{sep}esc")
        } else {
            "esc".to_string()
        };
        let inner = panel(frame, area, theme, caps, &self.title, &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let text = Paragraph::new(Line::from(Span::styled(
            self.question.clone(),
            theme.style(Role::Text),
        )))
        .wrap(Wrap { trim: true });
        frame.render_widget(text, inner);
    }
}
