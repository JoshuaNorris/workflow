//! One line: what the selection is, and what the keys do — or, while the pane
//! has the keyboard, that it does and how to get it back.
//!
//! The hints are generated from the keymap rather than typed out, so this line
//! and the help overlay cannot drift apart — and rebinding a key changes both.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::input::route::HATCH;
use crate::input::Action;
use crate::model::tree::NodeKind;
use crate::model::Model;
use crate::theme::Role;

/// While locked, the footer says so first and says nothing else but the way
/// out: a user whose arrows have stopped moving the tree needs to know why, and
/// every other hint would be a lie while the pane has the keys.
///
/// The hatch is the one hint not read out of the keymap, because it is the one
/// key no keymap holds (D5).
const LOCKED_BADGE: &str = " INPUT ";
const LOCKED_HINT: &str = "back to tree";

/// While a project is held, the same: the arrows and Enter have changed what
/// they mean, and the footer says so and says nothing else.
const MOVING_BADGE: &str = " MOVING ";

/// Which actions are worth a hint, in the order they earn one.
///
/// Curated, and deliberately shorter than the keymap. One line cannot hold
/// every binding and should not try: `?` is on the list precisely so the rest
/// has somewhere to be. This is a layout decision and belongs to the footer —
/// what the *keys* are is not, and is read out of the map below.
const OFFERED: &[Action] = &[
    Action::Quit,
    Action::Open,
    Action::SelectNext,
    Action::Collapse,
    Action::Jump,
    Action::Help,
    Action::PageUp,
];

/// The hints, with their keys read out of the keymap rather than typed out.
///
/// This used to be a hardcoded list that happened to match the map, and the
/// help screen caught it: rebind fold-all and the footer went on advertising
/// `v`. A hint is a promise about what a key does, and the only way to keep it
/// is to ask the thing that decides. An action nothing is bound to is silently
/// absent, which is the right answer — the alternative is offering a key that
/// does nothing.
fn hints(m: &Model) -> Vec<(String, &'static str)> {
    let scrolled = m.pane.as_ref().is_some_and(|p| p.is_scrolled());
    let mut hints = Vec::with_capacity(OFFERED.len());
    for &action in OFFERED {
        let Some(what) = worth_saying(m, action, scrolled) else {
            continue;
        };
        // Every chord that does the same *thing*, so up and down are one hint.
        let keys: Vec<String> = m
            .keymap
            .bindings()
            .iter()
            .filter(|b| b.action.label() == action.label())
            .map(|b| b.chord.name())
            .collect();
        if keys.is_empty() {
            continue;
        }
        hints.push((compact(&keys, m), what));
    }
    hints
}

/// What to say about an action here, or `None` to leave it out. An action that
/// would do nothing is worse than absent: the footer is the one place the app
/// promises something, and a promise it will not keep is how a user stops
/// trusting the rest of them.
fn worth_saying(m: &Model, action: Action, scrolled: bool) -> Option<&'static str> {
    match action {
        Action::Open => match m.selected_session_status() {
            Some(crate::harness::PAST) => Some("pick up"),
            _ => m.can_lock_pane().then_some("type"),
        },
        Action::PageUp | Action::PageDown => m.pane.is_some().then_some("scroll"),
        // Esc on a pane scrolled back goes to the live screen, not out.
        Action::Quit if scrolled => Some("back to live"),
        _ => Some(action.label()),
    }
}

/// Several chord names as one short hint. The arrow pairs collapse to glyphs
/// where the terminal has them, because `up/down move` spends nine columns
/// saying what `↑↓ move` says in two — everything else is joined as it is.
fn compact(keys: &[String], m: &Model) -> String {
    let joined = keys.join("/");
    match (m.caps.unicode, joined.as_str()) {
        (true, "down/up" | "up/down") => "↑↓".to_string(),
        (true, "left/right" | "right/left") => "←→".to_string(),
        (false, "down/up" | "up/down") => "up/dn".to_string(),
        (false, "left/right" | "right/left") => "lt/rt".to_string(),
        (_, "pgup/pgdn" | "pgdn/pgup") => "pgup/dn".to_string(),
        _ => joined,
    }
}

pub fn draw(frame: &mut Frame, m: &Model, area: Rect) {
    if area.height == 0 {
        return;
    }
    let (mut spans, hints) = if m.pane_locked {
        let badge = Span::styled(LOCKED_BADGE, m.theme.style(Role::Accent).reversed());
        let hint = (HATCH.name(), LOCKED_HINT);
        (vec![badge, Span::raw("  ")], vec![hint])
    } else if m.reordering.is_some() {
        let badge = Span::styled(MOVING_BADGE, m.theme.style(Role::Accent).reversed());
        let hints = vec![
            (compact(&["up".to_string(), "down".to_string()], m), "move"),
            ("enter".to_string(), "place"),
            ("esc".to_string(), "cancel"),
        ];
        (vec![badge, Span::raw("  ")], hints)
    } else {
        let hints = hints(m);
        // Leave the first hint its room before the selection takes any.
        // A Windows worktree path is long enough to fill the line on its
        // own, and a footer that is nothing but the thing you are already
        // looking at has stopped being a footer.
        let reserved = hints
            .first()
            .map_or(0, |(k, w)| k.chars().count() + 1 + w.chars().count() + 2);
        let room = (area.width as usize).saturating_sub(reserved + 1);
        let mut spans = vec![Span::styled(" ", m.theme.style(Role::Dim))];
        spans.extend(selection_spans(m, room));
        spans.push(Span::raw("  "));
        (spans, hints)
    };

    // Hints are dropped whole rather than clipped: a line ending in "q qui"
    // reads as a bug. The selection keeps the space it needs; the hints take
    // what is left, in order, and the rest is what the help overlay is for.
    let mut used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
    let separator = m.caps.separator();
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
        spans.push(Span::styled(keys.clone(), m.theme.style(Role::Muted)));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(*what, m.theme.style(Role::Dim)));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// What is selected, in at most `room` columns. The label is what gives way:
/// its kind and its status are short and fixed, and they are the parts you
/// cannot work out by looking at the row the cursor is on.
fn selection_spans(m: &Model, room: usize) -> Vec<Span<'static>> {
    let rows = m.tree.rows();
    let Some(row) = rows.get(m.tree.selected_index()) else {
        return Vec::new();
    };
    let kind = match row.kind {
        NodeKind::Project => "project",
        NodeKind::Worktree => "worktree",
        NodeKind::Session => "session",
        NodeKind::Folder => "folder",
        NodeKind::Divider => return Vec::new(),
    };
    let status = row.status.map(|id| m.harness.status(id));
    let fixed = kind.chars().count()
        + 1
        + status.map_or(0, |s| 2 + s.label.chars().count())
        + if row.rolled_up { 6 } else { 0 };
    let mut spans = vec![
        Span::styled(kind, m.theme.style(Role::Dim)),
        Span::raw(" "),
        Span::styled(
            shorten(&row.label, room.saturating_sub(fixed), m),
            m.theme.style(Role::Text),
        ),
    ];
    if let Some(kind) = status {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(kind.label, m.theme.style(kind.role)));
        if row.rolled_up {
            spans.push(Span::styled(" below", m.theme.style(Role::Dim)));
        }
    }
    spans
}

/// The tail of a label that will not fit, since the tail of a path is the
/// part that identifies it. Measured in characters, not columns: this is one
/// line of chrome at the very bottom, and over-cutting a CJK name here costs
/// a blank column while under-cutting one costs nothing at all.
fn shorten(label: &str, room: usize, m: &Model) -> String {
    let len = label.chars().count();
    if len <= room {
        return label.to_string();
    }
    if room <= 1 {
        return String::new();
    }
    let ellipsis = m.caps.pick('…', '~');
    let tail: String = label.chars().skip(len - (room - 1)).collect();
    format!("{ellipsis}{tail}")
}
