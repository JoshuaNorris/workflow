//! Bring a put-away conversation back.
//!
//! A short list of the conversations a project has had put away, most recently
//! written first, and one key to choose: Enter sends the request and closes.
//! No question first — nothing is lost by it, the conversation just becomes a
//! row of the project again, which is the mirror of the Backspace that put it
//! away.
//!
//! A project with copies on other machines lists what every copy has put
//! away, each saying the machine it is on unless it is this one, and Enter
//! brings it back where it was. A machine that could not be asked is named on
//! a last line, so a box that was down never reads as a box with nothing.
//!
//! The list is a **snapshot**, the daemon's answer at the moment it was asked.
//! One that has gone from the shelf by the time it is chosen (put back from a
//! terminal, say) is answered by the daemon in words, which is where every
//! stale choice is handled.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use wf_core::proto::{Archived, EntityId, Request};

use crate::input::{Key, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, Overlay, OverlayOutcome};

const WIDTH: u16 = 64;

/// One put-away conversation, and which copy of the project it belongs to.
#[derive(Clone, Debug)]
pub struct ShelfItem {
    /// The copy it was put away from, which is where it comes back.
    pub copy: EntityId,
    pub archived: Archived,
    /// The machine that copy is on, when the list should say: another
    /// machine's, in a project that is on more than one.
    pub machine: Option<String>,
}

pub struct Shelf {
    items: Vec<ShelfItem>,
    /// The machines that could not be asked, as a last line, when any.
    missed: Option<String>,
    /// Seconds since the epoch when the list was opened, for "3h ago".
    now: u64,
    cursor: usize,
    scroll: usize,
    /// Rows the last frame had room for. Zero until the first frame, which
    /// pages by one row rather than guess high.
    height: usize,
}

impl Shelf {
    pub fn new(items: Vec<ShelfItem>, missed: Option<String>, now: u64) -> Shelf {
        Shelf {
            items,
            missed,
            now,
            cursor: 0,
            scroll: 0,
            height: 0,
        }
    }

    fn move_cursor(&mut self, delta: isize) -> OverlayOutcome {
        let last = self.items.len().saturating_sub(1);
        self.cursor = self.cursor.saturating_add_signed(delta).min(last);
        self.show_cursor();
        OverlayOutcome::Consumed
    }

    /// The one place `scroll` is written: the cursor's row is always on the
    /// panel, and no blank rows are left under a list long enough to fill it.
    fn show_cursor(&mut self) -> bool {
        let before = self.scroll;
        let height = self.rows().max(1);
        self.scroll = self.scroll.min(self.items.len().saturating_sub(height));
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + height {
            self.scroll = self.cursor + 1 - height;
        }
        before != self.scroll
    }
}

impl Shelf {
    /// Rows for the list itself: what the panel has, less the last line
    /// naming the machines that could not be asked.
    fn rows(&self) -> usize {
        let note = usize::from(self.missed.is_some());
        self.height
            .saturating_sub(note)
            .max(usize::from(self.height > 0))
    }
}

/// How long ago, in the one unit that reads fastest.
fn ago(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86_399 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86_400),
    }
}

impl Overlay for Shelf {
    fn title(&self) -> &str {
        "bring back"
    }

    fn on_key(&mut self, chord: KeyChord, fx: &mut Vec<Effect>) -> OverlayOutcome {
        if !chord.mods.is_none() && !chord.mods.shift {
            return OverlayOutcome::Consumed;
        }
        match chord.key {
            Key::Esc => OverlayOutcome::Close,
            Key::Enter => {
                if let Some(item) = self.items.get(self.cursor) {
                    fx.push(Effect::Send(Request::Unarchive {
                        project: item.copy,
                        id: item.archived.id.clone(),
                    }));
                }
                OverlayOutcome::Close
            }
            Key::Down => self.move_cursor(1),
            Key::Up => self.move_cursor(-1),
            Key::PageDown => self.move_cursor(self.rows().max(1) as isize),
            Key::PageUp => self.move_cursor(-(self.rows().max(1) as isize)),
            _ => OverlayOutcome::Consumed,
        }
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        let note = u16::from(self.missed.is_some());
        centered(screen, WIDTH, self.items.len() as u16 + note + 2)
    }

    fn measured(&mut self, area: Rect) -> bool {
        // Exactly what `draw` gets: the border takes a row top and bottom.
        let before = (self.height, self.cursor, self.scroll);
        self.height = area.height.saturating_sub(2) as usize;
        self.cursor = self.cursor.min(self.items.len().saturating_sub(1));
        self.show_cursor();
        before != (self.height, self.cursor, self.scroll)
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        let hint = format!("enter{sep}esc");
        let inner = panel(frame, area, theme, caps, "bring back", &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let width = inner.width as usize;
        let mut lines: Vec<Line> = self
            .items
            .iter()
            .enumerate()
            .skip(self.scroll)
            .take(self.rows())
            .map(|(i, item)| {
                let selected = i == self.cursor;
                let age = match &item.machine {
                    Some(machine) => {
                        format!("@{machine}  {}", ago(self.now, item.archived.updated))
                    }
                    None => ago(self.now, item.archived.updated),
                };
                // The caret in front, two spaces before the age, and the title
                // cut at the end to what is left.
                let room = width.saturating_sub(2 + 2 + age.width());
                let title = fit(&item.archived.title, room, caps);
                let pad = room.saturating_sub(title.width());
                let name = if selected {
                    theme.style(Role::Text).bold()
                } else {
                    theme.style(Role::Muted)
                };
                Line::from(vec![
                    Span::styled(
                        if selected { "> " } else { "  " }.to_string(),
                        theme.style(Role::Accent),
                    ),
                    Span::styled(title, name),
                    Span::raw(" ".repeat(pad + 2)),
                    Span::styled(age, theme.style(Role::Dim)),
                ])
            })
            .collect();
        if let Some(missed) = &self.missed {
            let room = width.saturating_sub(2);
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(fit(missed, room, caps), theme.style(Role::Dim)),
            ]));
        }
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
