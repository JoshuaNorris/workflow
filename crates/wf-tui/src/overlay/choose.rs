//! Pick one of a short list (M3.27): where a new task should run, or which
//! project on another machine this one is a copy of.
//!
//! Each row is a label, a few quiet words after it, and what choosing it
//! does. A row that cannot be chosen — a machine that is down, say — is still
//! shown, dimmed, so the list says why it is not there rather than leaving
//! the person to wonder; the cursor steps over it.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use crate::input::{Action, Key, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, Overlay, OverlayOutcome};

const WIDTH: u16 = 60;

/// One row.
pub struct Choice {
    pub label: String,
    /// Said after the label, quieter: a machine's state, a project's machine.
    pub note: String,
    /// What choosing it does, or `None` for a row that cannot be chosen.
    pub act: Option<Action>,
}

pub struct Choose {
    title: String,
    items: Vec<Choice>,
    cursor: usize,
    scroll: usize,
    height: usize,
}

impl Choose {
    /// The list, with the cursor on `start` — or on the first row that can be
    /// chosen, when `start` cannot.
    pub fn new(title: impl Into<String>, items: Vec<Choice>, start: usize) -> Choose {
        let mut choose = Choose {
            title: title.into(),
            items,
            cursor: start,
            scroll: 0,
            height: 0,
        };
        if choose.items.get(start).is_none_or(|c| c.act.is_none()) {
            choose.cursor = choose
                .items
                .iter()
                .position(|c| c.act.is_some())
                .unwrap_or(0);
        }
        choose
    }

    /// Where the cursor is, for a test to read.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Step to the next row that can be chosen in this direction, if any.
    fn step(&mut self, down: bool) -> OverlayOutcome {
        let next = if down {
            (self.cursor + 1..self.items.len()).find(|i| self.items[*i].act.is_some())
        } else {
            (0..self.cursor)
                .rev()
                .find(|i| self.items[*i].act.is_some())
        };
        if let Some(next) = next {
            self.cursor = next;
            self.show_cursor();
        }
        OverlayOutcome::Consumed
    }

    fn show_cursor(&mut self) -> bool {
        let before = self.scroll;
        let height = self.height.max(1);
        self.scroll = self.scroll.min(self.items.len().saturating_sub(height));
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + height {
            self.scroll = self.cursor + 1 - height;
        }
        before != self.scroll
    }
}

impl Overlay for Choose {
    fn title(&self) -> &str {
        &self.title
    }

    fn on_key(&mut self, chord: KeyChord, _fx: &mut Vec<Effect>) -> OverlayOutcome {
        if !chord.mods.is_none() && !chord.mods.shift {
            return OverlayOutcome::Consumed;
        }
        match chord.key {
            Key::Esc => OverlayOutcome::Close,
            Key::Enter => match self.items.get(self.cursor).and_then(|c| c.act) {
                Some(act) => OverlayOutcome::Act(act),
                None => OverlayOutcome::Consumed,
            },
            Key::Down => self.step(true),
            Key::Up => self.step(false),
            _ => OverlayOutcome::Consumed,
        }
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        centered(screen, WIDTH, self.items.len() as u16 + 2)
    }

    fn measured(&mut self, area: Rect) -> bool {
        let before = (self.height, self.scroll);
        self.height = area.height.saturating_sub(2) as usize;
        self.show_cursor();
        before != (self.height, self.scroll)
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        let hint = format!("enter{sep}esc");
        let inner = panel(frame, area, theme, caps, &self.title, &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let width = inner.width as usize;
        let lines: Vec<Line> = self
            .items
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(inner.height as usize)
            .map(|(i, item)| {
                let selected = i == self.cursor;
                let can = item.act.is_some();
                let room = width.saturating_sub(2 + 2 + item.note.width());
                let label = fit(&item.label, room, caps);
                let pad = room.saturating_sub(label.width());
                let style = match (can, selected) {
                    (false, _) => theme.style(Role::Dim),
                    (true, true) => theme.style(Role::Text).bold(),
                    (true, false) => theme.style(Role::Muted),
                };
                Line::from(vec![
                    Span::styled(
                        if selected { "> " } else { "  " }.to_string(),
                        theme.style(Role::Accent),
                    ),
                    Span::styled(label, style),
                    Span::raw(" ".repeat(pad + 2)),
                    Span::styled(item.note.clone(), theme.style(Role::Dim)),
                ])
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

/// `text` cut to at most `room` columns, with an ellipsis where it was cut.
fn fit(text: &str, room: usize, caps: Caps) -> String {
    if text.width() <= room {
        return text.to_string();
    }
    let mut out = String::new();
    for c in text.chars() {
        if out.width() + 1 >= room {
            break;
        }
        out.push(c);
    }
    out.push(caps.pick('…', '~'));
    out
}
