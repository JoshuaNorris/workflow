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
use unicode_width::UnicodeWidthStr;

use crate::input::{Key, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, width_within, Overlay, OverlayOutcome};

const WIDTH: u16 = 60;

/// The extra a confirmation can offer: one line, tickable, with the effect
/// that replaces the plain one once it has been.
struct Extra {
    label: String,
    on: bool,
    instead: Effect,
    /// Whether the last frame had room to draw it.
    ///
    /// **A box nobody can see may not delete anything.** On a panel too short
    /// for its last line the box is not drawn, but space is still a key and
    /// `y` is still yes — so without this, two keystrokes on a six-row
    /// terminal would remove checkouts from disk with nothing on screen having
    /// ever said a box existed. Nothing drawn yet counts as not drawn, which
    /// is the safe way round.
    shown: bool,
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
            shown: false,
        });
        self
    }

    fn answerable(&self) -> bool {
        self.yes.is_some()
    }

    /// Whether the box is there to be ticked and acted on — which is to say,
    /// whether the person can see it.
    fn tickable(&self) -> bool {
        self.extra.as_ref().is_some_and(|extra| extra.shown)
    }

    /// What yes means right now.
    fn answer(&mut self) -> Option<Effect> {
        let plain = self.yes.take()?;
        match self.extra.take() {
            Some(extra) if extra.on && extra.shown => Some(extra.instead),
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
            Key::Char(' ') if self.tickable() => {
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
        let inside = width_within(screen, WIDTH).saturating_sub(2).max(1);
        let text = wrapped(&self.question, inside);
        let extra = if self.extra.is_some() { 2 } else { 0 };
        centered(screen, WIDTH, text.saturating_add(extra).saturating_add(2))
    }

    /// The tick's state is only honest if the tick was on the frame, and this
    /// is where an overlay is told what the frame gave it.
    fn measured(&mut self, area: Rect) -> bool {
        // Exactly what `draw` gets: the border takes a row top and bottom.
        let shown = room_for_the_box(area.height.saturating_sub(2));
        if let Some(extra) = self.extra.as_mut() {
            extra.shown = shown;
        }
        // Nothing on the frame just drawn is wrong because of this — the box
        // was drawn or not on the same arithmetic. Only what `y` may mean has
        // been settled.
        false
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        // The same arithmetic `measured` does, so the footer never offers a key
        // for a box that is not on the panel.
        let boxed = self.extra.is_some() && room_for_the_box(area.height.saturating_sub(2));
        let hint = match (self.answerable(), boxed) {
            (true, true) => format!("space{sep}y{sep}esc"),
            (true, false) => format!("y{sep}esc"),
            _ => "esc".to_string(),
        };
        let inner = panel(frame, area, theme, caps, &self.title, &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let (words, box_line) = if boxed {
            (
                Rect {
                    height: inner.height - 2,
                    ..inner
                },
                Some(Rect {
                    y: inner.bottom() - 1,
                    height: 1,
                    ..inner
                }),
            )
        } else {
            (inner, None)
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

/// Whether a panel with this much room inside it has space for the tick as
/// well as the question: one line for the box, and one to keep it off the
/// text.
fn room_for_the_box(inside: u16) -> bool {
    inside > 2
}

/// How many lines `text` takes at this width, wrapped on whitespace — the same
/// greedy break ratatui makes, counted before the frame rather than after it.
///
/// Measured in cells, not characters: an em dash is one of each, but a CJK
/// glyph is two cells wide and counting it as one would put the panel back to
/// clipping its own last line, which is the bug this exists to prevent.
fn wrapped(text: &str, width: u16) -> u16 {
    let width = width.max(1) as usize;
    let mut lines: u16 = 1;
    let mut used = 0usize;
    for word in text.split_whitespace() {
        let len = word.width().max(1);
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
    fn a_wide_glyph_takes_the_two_cells_it_is_drawn_in() {
        // Counting characters where the terminal counts cells is how a panel
        // comes to be a line shorter than its own text, which is the bug this
        // measurement exists to prevent.
        assert_eq!(wrapped("日本語", 6), 1);
        assert_eq!(wrapped("日本語", 4), 2);
    }

    #[test]
    fn a_word_too_long_for_the_line_still_gets_its_lines() {
        assert_eq!(wrapped(&"a".repeat(25), 10), 3);
    }
}
