//! Every key there is, read out of the map that binds them.
//!
//! Nothing here types out a keybinding. The rows are generated from
//! [`Keymap::bindings`](crate::Keymap::bindings) and
//! [`Action::label`](crate::Action::label), so a binding that changes changes
//! here, and a binding that is removed disappears from here — the drift between
//! a help screen and the keys it describes is not a bug that can be fixed, only
//! a bug that can be made impossible.
//!
//! The status legend comes from the harness the same way (the Layer 4 seam), so
//! the glyphs explained are the glyphs drawn, including in ASCII.
//!
//! Two things are typed out, and both are things no keymap holds: the hatch,
//! which is unbindable by design (D5), and the mouse, which is not a chord.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::input::route::{HATCH, HATCH_ALSO};
use crate::input::{Action, Key, KeyChord};
use crate::model::Model;
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, Overlay, OverlayOutcome};

/// One line of the screen: a heading, a blank, or a key and what it does.
enum Row {
    Heading(&'static str),
    Blank,
    /// `(keys, what it does, the role to draw the left column in)`
    Entry(String, String, Role),
}

pub struct Help {
    rows: Vec<Row>,
    /// Widest left column, so the two columns line up without measuring twice.
    gutter: usize,
    /// First visible row. Help outgrows a 24-row terminal as soon as a harness
    /// declares more than a handful of statuses, and a help screen with its
    /// bottom cut off is the specific thing this is meant to prevent.
    scroll: usize,
    /// Rows the last frame had room for. Filled in by `measured`, which is how
    /// every rect in this app reaches the model (Rule 1).
    height: usize,
}

impl Help {
    pub fn new(m: &Model) -> Help {
        let mut rows = vec![Row::Heading("keys")];

        // Grouped by what the action *says it does*, in binding order, so `up`
        // and `down` are one "move" line rather than two identical ones.
        let mut done: Vec<&'static str> = Vec::new();
        for binding in m.keymap.bindings() {
            let label = binding.action.label();
            if done.contains(&label) {
                continue;
            }
            done.push(label);
            let keys: Vec<String> = m
                .keymap
                .bindings()
                .iter()
                .filter(|b| b.action.label() == label)
                .map(|b| b.chord.name())
                .collect();
            rows.push(Row::Entry(
                keys.join(" / "),
                label.to_string(),
                Role::Accent,
            ));
        }

        // The hatch is deliberately not in the map (D5): it can never be
        // rebound, so it can never be read back out of one.
        rows.push(Row::Entry(
            format!("{} / {}", HATCH.name(), HATCH_ALSO.name()),
            "back to the tree, from anywhere".to_string(),
            Role::Warn,
        ));

        rows.push(Row::Blank);
        rows.push(Row::Heading("mouse"));
        // The key that hands the pane the keyboard, read out of the map like
        // every other key here rather than typed out, so a rebind moves it.
        //
        // It is on this line because of the surprise underneath it: a click in
        // the pane moves the child's own cursor, so it plainly *worked*, and
        // the next key still goes to the tree — where an arrow changes the
        // selection and the pane you just clicked into is replaced by another.
        // Until clicking a pane is decided to take the keyboard or not, this
        // sentence is the only warning there is.
        let lock = m
            .keymap
            .bindings()
            .iter()
            .find(|b| b.action == Action::Open)
            .map_or_else(|| "enter".to_string(), |b| b.chord.name());
        for (keys, what) in [
            (
                "click",
                "select a row, or put the cursor in the pane".to_string(),
            ),
            (
                "",
                format!("{lock} first: a click alone does not send typing"),
            ),
            ("wheel", "scroll the list, or the pane under it".to_string()),
        ] {
            rows.push(Row::Entry(keys.to_string(), what, Role::Muted));
        }

        rows.push(Row::Blank);
        rows.push(Row::Heading("what the dots mean"));
        // Highest rank first: the order the rollup itself uses, so the legend
        // doubles as "which of these wins on a folded project".
        let mut statuses: Vec<_> = m.harness.statuses().iter().collect();
        statuses.sort_by_key(|k| std::cmp::Reverse(k.rank));
        for kind in statuses {
            let glyph = m.caps.pick(kind.glyph.unicode, kind.glyph.ascii);
            rows.push(Row::Entry(
                glyph.to_string(),
                kind.label.to_string(),
                kind.role,
            ));
        }

        let gutter = rows
            .iter()
            .filter_map(|r| match r {
                Row::Entry(keys, _, _) => Some(keys.chars().count()),
                _ => None,
            })
            .max()
            .unwrap_or(0);

        Help {
            rows,
            gutter,
            scroll: 0,
            height: 0,
        }
    }

    /// Widest line, so the panel is as wide as it needs to be and no wider.
    fn width(&self) -> u16 {
        let widest = self
            .rows
            .iter()
            .map(|r| match r {
                Row::Heading(text) => text.chars().count(),
                Row::Blank => 0,
                Row::Entry(_, what, _) => self.gutter + 2 + what.chars().count(),
            })
            .max()
            .unwrap_or(20);
        (widest as u16).saturating_add(4)
    }

    fn scroll_by(&mut self, delta: isize) -> OverlayOutcome {
        let max = self.rows.len().saturating_sub(self.height.max(1));
        self.scroll = self.scroll.saturating_add_signed(delta).min(max);
        OverlayOutcome::Consumed
    }

    fn line(&self, row: &Row, theme: &Theme) -> Line<'static> {
        match row {
            Row::Heading(text) => Line::from(Span::styled(
                text.to_string(),
                theme.style(Role::Muted).underlined(),
            )),
            Row::Blank => Line::from(""),
            Row::Entry(keys, what, role) => {
                let pad = " ".repeat(self.gutter.saturating_sub(keys.chars().count()));
                Line::from(vec![
                    Span::raw(pad),
                    Span::styled(keys.clone(), theme.style(*role)),
                    Span::raw("  "),
                    Span::styled(what.clone(), theme.style(Role::Text)),
                ])
            }
        }
    }
}

impl Overlay for Help {
    fn title(&self) -> &str {
        "keys"
    }

    fn on_key(&mut self, chord: KeyChord, _fx: &mut Vec<Effect>) -> OverlayOutcome {
        let page = (self.height as isize - 1).max(1);
        match chord.key {
            // Three ways out, because all three are things people try.
            Key::Esc | Key::Enter | Key::Char('?') => OverlayOutcome::Close,
            Key::Down => self.scroll_by(1),
            Key::Up => self.scroll_by(-1),
            Key::PageDown => self.scroll_by(page),
            Key::PageUp => self.scroll_by(-page),
            Key::Home => self.scroll_by(isize::MIN / 2),
            Key::End => self.scroll_by(isize::MAX / 2),
            // Everything else is swallowed rather than passed: a help screen
            // that folds the tree behind it while you read it is a trap.
            _ => OverlayOutcome::Consumed,
        }
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        centered(screen, self.width(), self.rows.len() as u16 + 2)
    }

    fn measured(&mut self, area: Rect) -> bool {
        let before = (self.height, self.scroll);
        self.height = area.height.saturating_sub(2) as usize;
        let max = self.rows.len().saturating_sub(self.height.max(1));
        self.scroll = self.scroll.min(max);
        before != (self.height, self.scroll)
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let fits = self.rows.len() <= area.height.saturating_sub(2) as usize;
        let hint = if fits {
            "esc".to_string()
        } else {
            format!("up/down{}esc", caps.separator())
        };
        let inner = panel(frame, area, theme, caps, "keys", &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let first = self.scroll.min(self.rows.len());
        let lines: Vec<Line> = self.rows[first..]
            .iter()
            .take(inner.height as usize)
            .map(|row| self.line(row, theme))
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    }
}
