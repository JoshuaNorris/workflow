//! One line: what the selection is, and what the keys do — or, while the pane
//! has the keyboard, that it does and how to get it back.
//!
//! The hints are generated from the keymap's own vocabulary rather than typed
//! out, so M3.7's help overlay and this line cannot drift apart.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::model::status;
use crate::model::tree::NodeKind;
use crate::model::Model;
use crate::theme::Role;

/// While locked, the footer says so first and says nothing else but the way
/// out: a user whose arrows have stopped moving the tree needs to know why, and
/// every other hint would be a lie while the pane has the keys.
const LOCKED_BADGE: &str = " INPUT ";
const LOCKED_HINT: (&str, &str) = ("ctrl+q", "back to tree");

/// Every binding there is, which is the point of keeping the map this small:
/// the footer *is* the help until M3.7 gives it an overlay.
///
/// `enter type` appears only where Enter would do it — on a session, with a
/// live pane — and goes first there, because it is the one thing a session row
/// is for.
fn hints(m: &Model) -> Vec<(&'static str, &'static str)> {
    let arrows = if m.caps.unicode {
        [("↑↓", "move"), ("←→", "fold")]
    } else {
        [("up/dn", "move"), ("lt/rt", "fold")]
    };
    let mut hints = Vec::with_capacity(6);
    // Scrolled back, Esc goes back to the live screen — the way out of where
    // the wheel put you, so it goes first and says so.
    let scrolled = m.pane.as_ref().is_some_and(|p| p.is_scrolled());
    if scrolled {
        hints.push(("esc", "back to live"));
    }
    if m.can_lock_pane() {
        hints.push(("enter", "type"));
    }
    hints.extend([arrows[0], arrows[1], ("v/z", "fold all")]);
    if !scrolled {
        hints.push(("esc", "quit"));
    }
    if m.pane.is_some() {
        hints.push(("pgup/dn", "scroll"));
    }
    hints
}

pub fn draw(frame: &mut Frame, m: &Model, area: Rect) {
    if area.height == 0 {
        return;
    }
    let (mut spans, hints) = if m.pane_locked {
        let badge = Span::styled(LOCKED_BADGE, m.theme.style(Role::Accent).reversed());
        (vec![badge, Span::raw("  ")], vec![LOCKED_HINT])
    } else {
        let mut spans = vec![Span::styled(" ", m.theme.style(Role::Dim))];
        spans.extend(selection_spans(m));
        spans.push(Span::raw("  "));
        (spans, hints(m))
    };

    // Hints are dropped whole rather than clipped: a line ending in "q qui"
    // reads as a bug. The selection keeps the space it needs; the hints take
    // what is left, in order, and the rest is what the help overlay is for.
    let mut used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let separator = " · ";
    for (i, (keys, what)) in hints.iter().enumerate() {
        let sep = if i > 0 { separator.chars().count() } else { 0 };
        let width = sep + keys.chars().count() + 1 + what.chars().count();
        if used + width > area.width as usize {
            break;
        }
        used += width;
        if i > 0 {
            spans.push(Span::styled(separator, m.theme.style(Role::Dim)));
        }
        spans.push(Span::styled(*keys, m.theme.style(Role::Muted)));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(*what, m.theme.style(Role::Dim)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn selection_spans(m: &Model) -> Vec<Span<'static>> {
    let rows = m.tree.rows();
    let Some(row) = rows.get(m.tree.selected_index()) else {
        return Vec::new();
    };
    let kind = match row.kind {
        NodeKind::Project => "project",
        NodeKind::Worktree => "worktree",
        NodeKind::Session => "session",
    };
    let mut spans = vec![
        Span::styled(kind, m.theme.style(Role::Dim)),
        Span::raw(" "),
        Span::styled(row.label.clone(), m.theme.style(Role::Text)),
    ];
    if let Some(id) = row.status {
        let kind = status::kind(id);
        spans.push(Span::raw("  "));
        spans.push(Span::styled(kind.label, m.theme.style(kind.role)));
        if row.rolled_up {
            spans.push(Span::styled(" below", m.theme.style(Role::Dim)));
        }
    }
    spans
}
