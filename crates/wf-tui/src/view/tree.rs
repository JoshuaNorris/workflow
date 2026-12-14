//! Drawing the tree. Reads the model; decides nothing.
//!
//! A row is `indent`, a twisty for parents, the status dot, and the label:
//!
//! ```text
//! v * workflow
//!   v * feat/tree-widget
//!       * m3.1 the tree
//! ```
//!
//! The dot is the signature idea: a project you folded an hour ago still tells
//! you that something under it wants you.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use wf_core::proto::EntityId;

use crate::harness::SessionView;
use crate::model::tree::{NodeKind, Row};
use crate::model::Model;
use crate::theme::Role;

/// Draws the pane and returns the rows viewport, which is what the loop feeds
/// back into the model as the scroll height.
pub fn draw(frame: &mut Frame, m: &Model, area: Rect) -> Rect {
    let title = if m.link.is_down() {
        let dot = m.caps.pick('·', '-');
        Span::styled(
            format!(" sessions {dot} offline "),
            m.theme.style(Role::Warn),
        )
    } else if m.reordering.is_some() {
        let dot = m.caps.pick('·', '-');
        Span::styled(
            format!(" sessions {dot} moving a project "),
            m.theme.style(Role::Accent),
        )
    } else {
        Span::styled(" sessions ", m.theme.style(Role::Accent))
    };
    let edge = if m.pane_locked {
        Role::Edge
    } else {
        Role::Accent
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(m.caps.borders())
        .border_style(m.theme.style(edge))
        .title(title);
    let inner = block.inner(area);
    // The other machines' lines come off the bottom first, so the rows, the
    // scrolling and the mouse all work in what is left.
    let inner = machines(frame, m, inner);

    if inner.width == 0 || inner.height == 0 {
        frame.render_widget(block, area);
        return inner;
    }

    let rows = m.tree.rows();
    let first = m.tree.scroll().min(rows.len());
    let visible = rows.len().saturating_sub(first).min(inner.height as usize);
    let selected = m.tree.selected();

    // The overflow count goes on the bottom border, not over the last row —
    // a row that silently loses its last few characters is worse than no
    // indicator at all.
    let block = match overflow(m, first, visible, rows.len()) {
        Some(text) => {
            block.title_bottom(Line::styled(text, m.theme.style(Role::Dim)).right_aligned())
        }
        None => block,
    };
    // Today's time, quietly, where the eye does not have to go looking for
    // it: on the border under the list, left of anything the overflow says.
    let today = m
        .today
        .as_ref()
        .and_then(|t| crate::model::time::today_line(&t.spans, m.caps.separator()));
    // On a narrow panel the accounts give way and the day's total stays.
    let room = (area.width as usize).saturating_sub(4);
    let today = today.map(|text| match text.split(m.caps.separator()).next() {
        Some(total) if text.chars().count() > room => total.to_string(),
        _ => text,
    });
    let block = match today {
        Some(text) if text.chars().count() <= room => block.title_bottom(Line::styled(
            format!(" {text} "),
            m.theme.style(Role::Muted),
        )),
        _ => block,
    };
    frame.render_widget(block, area);

    for (offset, row) in rows[first..first + visible].iter().enumerate() {
        let row_area = Rect {
            x: inner.x,
            y: inner.y + offset as u16,
            width: inner.width,
            height: 1,
        };
        let is_selected = row.id == selected;
        // A Paragraph styles its whole area, which is what carries the selection
        // bar across the full width rather than only under the text.
        let style = if is_selected {
            m.theme.selected()
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(line(row, m, is_selected, inner.width)).style(style),
            row_area,
        );
    }

    inner
}

/// The fewest rows the list keeps for itself before the machines' lines give
/// way: a list three rows tall is still a list, and below that the lines would
/// be most of the panel.
const LIST_FIRST: u16 = 3;

/// One line per other machine at the foot of the panel, under a rule, saying
/// where it stands (M3.26): connected, connecting, reconnecting, unreachable,
/// out of date or turned away. Always there with a hosts file, whether or not
/// the machine has projects in the list, so whether a box can be reached is
/// read at a glance rather than from its projects' names. Nothing without a
/// hosts file, and nothing when the panel is too short to spare the room.
///
/// Returns the area left for the list.
fn machines(frame: &mut Frame, m: &Model, inner: Rect) -> Rect {
    use crate::model::world::HostState;
    let lines: Vec<_> = m.world.hosts().collect();
    let need = lines.len() as u16 + 1;
    if lines.is_empty() || inner.width == 0 || inner.height < need + LIST_FIRST {
        return inner;
    }
    let top = inner.y + inner.height - need;
    let dash = m.caps.pick('─', '-').to_string();
    let label = "machines";
    let width = inner.width as usize;
    let rule = if width < label.len() + 4 {
        dash.repeat(width)
    } else {
        format!(
            "{} {label} {}",
            dash.repeat(2),
            dash.repeat(width - label.len() - 4)
        )
    };
    let at = |row: u16| Rect {
        x: inner.x,
        y: top + row,
        width: inner.width,
        height: 1,
    };
    frame.render_widget(
        Paragraph::new(Line::styled(rule, m.theme.style(Role::Dim))),
        at(0),
    );
    for (i, line) in lines.iter().enumerate() {
        let state = line.state();
        let (glyph, role) = match state {
            HostState::Connected => (m.caps.pick('●', '*'), Role::Accent),
            HostState::Connecting | HostState::Reconnecting => (m.caps.pick('○', 'o'), Role::Dim),
            HostState::Unreachable | HostState::OutOfDate => (m.caps.pick('●', '!'), Role::Warn),
            HostState::TurnedAway => (m.caps.pick('●', '!'), Role::Err),
        };
        let words = state.words();
        let room = width.saturating_sub(words.len() + 5);
        let text = Line::from(vec![
            Span::raw("  "),
            Span::styled(glyph.to_string(), m.theme.style(role)),
            Span::raw(" "),
            Span::styled(truncate(&line.name, room, m), m.theme.style(Role::Text)),
            Span::raw(" "),
            Span::styled(words, m.theme.style(role)),
        ]);
        frame.render_widget(Paragraph::new(text), at(i as u16 + 1));
    }
    Rect {
        height: inner.height - need,
        ..inner
    }
}

/// How many rows are out of sight, and which way. Cheaper to read than a
/// scrollbar at this width, and it survives a pane two columns wide.
fn overflow(m: &Model, first: usize, visible: usize, total: usize) -> Option<String> {
    let above = first;
    let below = total - first - visible;
    let (up, down) = (m.caps.pick('↑', '^'), m.caps.pick('↓', 'v'));
    match (above, below) {
        (0, 0) => None,
        (0, b) => Some(format!(" {b} below ")),
        (a, 0) => Some(format!(" {a} above ")),
        (a, b) => Some(format!(" {a}{up} {b}{down} ")),
    }
}

/// How much of a name has to survive before a badge is worth its room.
///
/// Under this the row is all tags and no name, which is the wrong way round:
/// the name is how a session is found, and a badge only qualifies it. A name
/// shorter than this never costs a badge anything — there is nothing to lose.
const ENOUGH_NAME: usize = 12;

/// The most room one badge may take.
///
/// A harness hands us whatever word it likes, and the one worth reading is the
/// *unusual* one — a mode nobody has a short name for arrives as the CLI
/// spells it, seventeen columns of `bypassPermissions`. Uncapped, it costs so
/// much room that it is dropped at every width the app is ever drawn at, so
/// the strangest thing on the row is the only thing never shown. Cut it
/// instead: four characters of something odd beats nothing at all.
const ENOUGH_BADGE: usize = 8;

fn line(row: &Row, m: &Model, is_selected: bool, width: u16) -> Line<'static> {
    let theme = &m.theme;
    if row.kind == NodeKind::Divider {
        let dash = m.caps.pick('─', '-').to_string();
        let width = width as usize;
        // A named line says its name a little way in, so the two lines are
        // told apart without reading anything below them.
        let rule = if row.label.is_empty() || width < row.label.len() + 4 {
            dash.repeat(width)
        } else {
            let rest = width - row.label.len() - 4;
            format!("{} {} {}", dash.repeat(2), row.label, dash.repeat(rest))
        };
        return Line::styled(rule, theme.style(Role::Dim));
    }
    // indent + twisty + dot + space
    let gutter = row.depth as usize * 2 + 4;
    let session = session(row);
    let priority = is_priority(row, m);
    let mut badges = badges(session.as_ref(), m);
    if priority {
        let star = m.caps.pick('★', '*').to_string();
        badges.insert(0, Span::styled(star, m.theme.style(Role::Priority)));
    }
    // Under a project on more than one machine, which one this session is on
    // when it is not this one (M3.27).
    if let Some(machine) = machine(row, m) {
        badges.insert(0, Span::styled(machine, m.theme.style(Role::Muted)));
    }
    if let Some(away) = elsewhere(row, m) {
        badges.insert(0, Span::styled(away, m.theme.style(Role::Accent)));
    }
    if is_muted(row, m) {
        badges.push(Span::styled("muted", m.theme.style(Role::Dim)));
    }
    // Badges are the harness's, so they keep their room and the label gives way
    // — a tag that says which model is running is useless cut in half, while a
    // session name reads fine with its tail missing. **Up to a point.** Past
    // it the badge is the first thing to go, from the end backwards, because
    // the row already carries a rank, a name and a state and the tag is the
    // least of the four.
    //
    // The test is against the room the row has, not against what is left after
    // the tags: a row with no name at all leaves nothing to compare, and the
    // badge would be hard-clipped at the pane edge with nothing saying so.
    let on_the_row = (width as usize).saturating_sub(gutter);
    let floor = ENOUGH_NAME.min(row.label.width());
    let mut tags = room_for(&badges);
    while !badges.is_empty() && on_the_row < floor + tags {
        badges.pop();
        tags = room_for(&badges);
    }
    let room = on_the_row.saturating_sub(tags);
    let label = truncate(&row.label, room, m);
    let mut spans = vec![
        Span::raw("  ".repeat(row.depth as usize)),
        Span::styled(twisty(row, m), theme.style(Role::Dim)),
        dot(row, m),
        Span::raw(" "),
        Span::styled(
            label,
            label_style(row, session.as_ref(), priority, m, is_selected),
        ),
    ];
    for badge in badges {
        spans.push(Span::raw(" "));
        spans.push(badge);
    }
    Line::from(spans)
}

/// The columns a run of badges costs, each with the space in front of it.
fn room_for(badges: &[Span<'static>]) -> usize {
    badges.iter().map(|b| b.content.width() + 1).sum()
}

/// The row as the harness sees it. Only a session is offered: a project is
/// ours, and a harness has nothing to say about it.
fn session(row: &Row) -> Option<SessionView<'_>> {
    (row.kind == NodeKind::Session).then(|| SessionView {
        label: &row.label,
        status: row.status,
        permission_mode: row.permission_mode.as_deref(),
        model: row.model.as_deref(),
    })
}

/// What the harness wants said about this session beyond its dot.
fn badges(session: Option<&SessionView>, m: &Model) -> Vec<Span<'static>> {
    let Some(session) = session else {
        return Vec::new();
    };
    m.harness
        .badges(session)
        .into_iter()
        .map(|b| Span::styled(truncate(&b.text, ENOUGH_BADGE, m), m.theme.style(b.role)))
        .collect()
}

/// Cut a label that will not fit, and say so.
///
/// Measured in display columns, not chars, so a CJK label is cut where it
/// actually runs out of room rather than twice as far along. This is our
/// chrome, so `unicode-width` is the right ruler here; pane content is the one
/// place it must never be used (D3). A hard clip at the pane edge is the thing
/// worth not shipping — an ellipsis says "there is more", a severed word says
/// nothing.
fn truncate(label: &str, room: usize, m: &Model) -> String {
    if label.width() <= room {
        return label.to_string();
    }
    let ellipsis = m.caps.pick('…', '~');
    if room <= 1 {
        return ellipsis.to_string().repeat(room);
    }
    let mut kept = String::new();
    let mut used = 0;
    for ch in label.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w > room - 1 {
            break;
        }
        used += w;
        kept.push(ch);
    }
    format!("{kept}{ellipsis}")
}

fn twisty(row: &Row, m: &Model) -> String {
    if !row.has_children {
        return "  ".to_string();
    }
    let glyph = if row.collapsed {
        m.caps.pick('▸', '>')
    } else {
        m.caps.pick('▾', 'v')
    };
    format!("{glyph} ")
}

fn dot(row: &Row, m: &Model) -> Span<'static> {
    let Some(id) = row.status else {
        return Span::raw(" ");
    };
    let kind = m.harness.status(id);
    let glyph = m.caps.pick(kind.glyph.unicode, kind.glyph.ascii);
    let mut style = m.theme.style(kind.role);
    // A rolled-up dot is a summary of something below, not a state of its own;
    // keeping it unemphasised stops a folded project from shouting louder than
    // the session it is speaking for.
    if !row.rolled_up {
        style = style.add_modifier(Modifier::BOLD);
    }
    Span::styled(glyph.to_string(), style)
}

/// For a project somebody is working on from another app: how long for, as a
/// clock that counts up. Counted against the daemon's last minute, so it moves
/// once a minute and a frame never asks the time.
fn elsewhere(row: &Row, m: &Model) -> Option<String> {
    if row.kind != NodeKind::Project {
        return None;
    }
    let since = m
        .world
        .project(EntityId(m.tree.node(row.id).key))?
        .elsewhere;
    if since == 0 {
        return None;
    }
    let now = m.today.as_ref().map_or(since, |t| t.now);
    let mins = now.saturating_sub(since) / 60;
    Some(format!("elsewhere {}:{:02}", mins / 60, mins % 60))
}

/// For a session under a linked project, the other machine it runs on.
fn machine(row: &Row, m: &Model) -> Option<String> {
    if row.kind != NodeKind::Session {
        return None;
    }
    let id = EntityId(m.tree.node(row.id).key);
    m.world.session_machine(id).map(|name| format!("@{name}"))
}

/// Whether this row is a project somebody marked as top priority.
fn is_priority(row: &Row, m: &Model) -> bool {
    row.kind == NodeKind::Project
        && m.world
            .project(EntityId(m.tree.node(row.id).key))
            .is_some_and(|p| p.priority)
}

/// Whether this row is a session or project somebody muted. The one thing
/// muting shows: everything else about the row is drawn as it always is.
fn is_muted(row: &Row, m: &Model) -> bool {
    matches!(row.kind, NodeKind::Project | NodeKind::Session)
        && m.world.is_muted(EntityId(m.tree.node(row.id).key))
}

fn label_style(
    row: &Row,
    session: Option<&SessionView>,
    priority: bool,
    m: &Model,
    is_selected: bool,
) -> Style {
    let theme = &m.theme;
    // Kept on the selection bar too, for the same reason as a model's colour.
    if priority {
        return theme.style(Role::Priority).add_modifier(Modifier::BOLD);
    }
    // A name the harness colours keeps its colour on the selection bar too:
    // the bar is where the eye already is, and a Fable session that turns
    // ordinary the moment it is selected stops being one you can tell apart.
    if let Some(role) = session.and_then(|s| m.harness.name_role(s)) {
        return theme.style(role);
    }
    if is_selected {
        // The selection bar already supplies fg and bg; overriding them here
        // would fight it.
        return Style::default();
    }
    match row.kind {
        NodeKind::Project => theme.style(Role::Text).add_modifier(Modifier::BOLD),
        NodeKind::Folder => theme.style(Role::Muted).add_modifier(Modifier::BOLD),
        NodeKind::Worktree => theme.style(Role::Muted),
        NodeKind::Session => theme.style(Role::Text),
        NodeKind::Divider => theme.style(Role::Dim),
    }
}
