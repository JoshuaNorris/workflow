//! One line: what the selection is, and what the keys do.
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

/// The four worth advertising. `PageUp`/`PageDown` and `Home`/`End` are bound
/// too, but a footer that lists everything is a help overlay (M3.7) in the wrong
/// place.
fn hints(m: &Model) -> [(&'static str, &'static str); 4] {
    let arrows = if m.caps.unicode {
        [("↑↓", "move"), ("←→", "fold")]
    } else {
        [("up/dn", "move"), ("lt/rt", "fold")]
    };
    [arrows[0], arrows[1], ("g/G", "ends"), ("q", "quit")]
}

pub fn draw(frame: &mut Frame, m: &Model, area: Rect) {
    if area.height == 0 {
        return;
    }
    let mut spans = vec![Span::styled(" ", m.theme.style(Role::Dim))];
    spans.extend(selection_spans(m));
    spans.push(Span::raw("  "));

    // Hints are dropped whole rather than clipped: a line ending in "q qui"
    // reads as a bug. The selection keeps the space it needs; the hints take
    // what is left, in order, and the rest is what the help overlay is for.
    let mut used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let separator = " · ";
    for (i, (keys, what)) in hints(m).iter().enumerate() {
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
