//! Are you sure?
//!
//! One thing in this app cannot be undone — putting a worktree away ends what
//! is running in it and removes the checkout — so one thing asks first. The
//! same overlay carries a message with no question in it, for the case where
//! the answer is "there is nothing here to do that to": a refusal the user can
//! read is better than a key that silently does nothing.
//!
//! And it carries an **opt-in**: one box, off until it is ticked, which sends a
//! different effect when it is. Forgetting a project is the only thing that
//! wants one, and it wants it for a reason the dialog is the last place to have
//! — the app's claim on the checkouts it cut dies with the project's row, so
//! the moment of forgetting is the last moment it can be spent. A box rather
//! than a second dialog, because it is the same question with one more part to
//! it, and not a question of its own.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;

use crate::input::{Key, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, Overlay, OverlayOutcome};

const WIDTH: u16 = 60;

/// The extra a confirmation can offer: one line, tickable, with the effect
/// that replaces the plain one once it has been.
struct Extra {
    label: String,
    on: bool,
    instead: Effect,
}

pub struct Confirm {
    title: String,
    question: String,
    /// What happens on yes. `None` makes this a message with an Esc on it.
    yes: Option<Effect>,
    extra: Option<Extra>,
}

impl Confirm {
    pub fn ask(title: impl Into<String>, question: impl Into<String>, yes: Effect) -> Confirm {
        Confirm {
            title: title.into(),
            question: question.into(),
            yes: Some(yes),
            extra: None,
        }
    }

    /// Something worth saying, with nothing to decide.
    pub fn say(title: impl Into<String>, what: impl Into<String>) -> Confirm {
        Confirm {
            title: title.into(),
            question: what.into(),
            yes: None,
            extra: None,
        }
    }

    /// Offer one more thing, off until the person turns it on. Answering yes
    /// with it on sends `instead`; answering yes without touching it sends what
    /// [`Confirm::ask`] was given, unchanged.
    ///
    /// Space toggles it — one box means no cursor to move and nothing to
    /// choose between, and a list of options would be a form rather than a
    /// confirmation.
    pub fn offering(mut self, label: impl Into<String>, instead: Effect) -> Confirm {
        self.extra = Some(Extra {
            label: label.into(),
            on: false,
            instead,
        });
        self
    }

    fn answerable(&self) -> bool {
        self.yes.is_some()
    }

    /// What yes means right now.
    fn answer(&mut self) -> Option<Effect> {
        let plain = self.yes.take()?;
        match self.extra.take() {
            Some(extra) if extra.on => Some(extra.instead),
            _ => Some(plain),
        }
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
            Key::Char(' ') if self.extra.is_some() => {
                if let Some(extra) = self.extra.as_mut() {
                    extra.on = !extra.on;
                }
                OverlayOutcome::Consumed
            }
            // Enter is *not* yes. The one destructive thing in the app should
            // need a letter typed on purpose, not the key people press to get
            // through a dialog.
            Key::Char('y') | Key::Char('Y') if self.answerable() => {
                if let Some(effect) = self.answer() {
                    fx.push(effect);
                }
                OverlayOutcome::Close
            }
            Key::Esc | Key::Enter | Key::Char('n') | Key::Char('N') => OverlayOutcome::Close,
            _ => OverlayOutcome::Consumed,
        }
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        // As tall as the question actually is. A fixed three lines was enough
        // while every question was one sentence; it silently ate the tail of
        // the ones that grew past it, which is the half of a panel about
        // deleting things that people most need to read.
        let width = WIDTH.min(screen.width.saturating_sub(4)).max(1);
        let text = wrapped(&self.question, width.saturating_sub(2).max(1));
        let extra = if self.extra.is_some() { 2 } else { 0 };
        centered(screen, WIDTH, text.saturating_add(extra).saturating_add(2))
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        let hint = match (self.answerable(), self.extra.is_some()) {
            (true, true) => format!("space{sep}y{sep}esc"),
            (true, false) => format!("y{sep}esc"),
            _ => "esc".to_string(),
        };
        let inner = panel(frame, area, theme, caps, &self.title, &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let (words, box_line) = match &self.extra {
            Some(_) if inner.height > 2 => (
                Rect {
                    height: inner.height - 2,
                    ..inner
                },
                Some(Rect {
                    y: inner.bottom() - 1,
                    height: 1,
                    ..inner
                }),
            ),
            _ => (inner, None),
        };
        let text = Paragraph::new(Line::from(Span::styled(
            self.question.clone(),
            theme.style(Role::Text),
        )))
        .wrap(Wrap { trim: true });
        frame.render_widget(text, words);

        if let (Some(extra), Some(at)) = (&self.extra, box_line) {
            // Ticked reads as accent, because it is the state that makes this
            // dialog touch the disk.
            let role = if extra.on { Role::Accent } else { Role::Muted };
            let mark = if extra.on { "[x]" } else { "[ ]" };
            let line = Line::from(Span::styled(
                format!("{mark} {}", extra.label),
                theme.style(role),
            ));
            frame.render_widget(Paragraph::new(line).wrap(Wrap { trim: true }), at);
        }
    }
}

/// How many lines `text` takes at this width, wrapped on whitespace — the same
/// greedy break ratatui makes, counted before the frame rather than after it.
fn wrapped(text: &str, width: u16) -> u16 {
    let width = width.max(1) as usize;
    let mut lines: u16 = 1;
    let mut used = 0usize;
    for word in text.split_whitespace() {
        let len = word.chars().count();
        if used == 0 {
            used = len;
        } else if used + 1 + len <= width {
            used += 1 + len;
        } else {
            lines = lines.saturating_add(1);
            used = len;
        }
        // A single word longer than the line takes as many as it needs.
        while used > width {
            lines = lines.saturating_add(1);
            used -= width;
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_measured_in_the_lines_it_will_take() {
        assert_eq!(wrapped("short", 20), 1);
        // "one two" / "three" / "four".
        assert_eq!(wrapped("one two three four", 9), 3);
        assert_eq!(wrapped("", 20), 1);
    }

    #[test]
    fn a_word_too_long_for_the_line_still_gets_its_lines() {
        assert_eq!(wrapped(&"a".repeat(25), 10), 3);
    }
}
