//! Drawing the agent pane: a border, the screen inside it, and what it is.
//!
//! The border's title names the session and its top corner the model it is on;
//! its bottom edge says when the program
//! has exited or the daemon has stopped answering, so a pane that has stopped
//! changing never looks like a pane that is merely quiet.

use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::model::{flow, Link, Model};
use crate::term::{ScreenView, ScreenWidget};
use crate::theme::Role;

/// What the loop needs back from drawing the pane.
pub struct Drawn {
    /// Where the screen goes, borders excluded. The pane is resized to this.
    pub inner: Rect,
    /// Where the host cursor belongs, when the pane has the keyboard.
    pub cursor: Option<Position>,
}

pub fn draw(frame: &mut Frame, m: &Model, area: Rect) -> Option<Drawn> {
    if area.width < 4 || area.height < 3 {
        return None;
    }
    let Some(pane) = &m.pane else {
        return Some(draw_empty(frame, m, area));
    };

    let edge = if m.pane_locked {
        Role::Accent
    } else {
        Role::Edge
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_set(m.caps.borders())
        .border_style(m.theme.style(edge))
        .title(Span::styled(
            format!(" {} ", pane.title),
            m.theme.style(Role::Muted),
        ));
    // Lost outranks exited: an exit reported before the connection went is
    // old news, and whether the child is still alive is exactly what nobody
    // can say while the daemon is not answering. Both outrank the harness,
    // which is describing a session we may no longer be hearing from.
    let notice = if m.pane_link().is_down() {
        let dot = m.caps.pick('·', '-');
        Some(
            match m.pane.as_ref().and_then(|p| pane_host(m, p.session.0)) {
                Some(host) => format!(" {host} lost {dot} reconnecting "),
                None => format!(" daemon lost {dot} reconnecting "),
            },
        )
    } else {
        pane.exited
            .map(|code| match code {
                Some(code) => format!(" exited with code {code} "),
                None => " exited ".to_string(),
            })
            .or_else(|| {
                let session = m.pane_session()?;
                let notice = m.harness.pane_notice(&session)?;
                Some(format!(" {notice} "))
            })
    };
    if let Some(text) = notice {
        block = block.title_bottom(Line::styled(text, m.theme.style(Role::Warn)).right_aligned());
    }
    if let Some(label) = m.pane_session().and_then(|s| m.harness.pane_label(&s)) {
        block = block.title_top(
            Line::styled(format!(" {label} "), m.theme.style(Role::Muted)).right_aligned(),
        );
    }
    // Scrolled back, the border says how far, so a pane that is not showing
    // the live screen never passes for one that is.
    if pane.is_scrolled() {
        let back = pane.lines_back();
        let up = m.caps.pick('↑', '^');
        let text = match back {
            1 => format!(" {up} 1 line back "),
            n => format!(" {up} {n} lines back "),
        };
        block = block.title_top(Line::styled(text, m.theme.style(Role::Accent)).right_aligned());
    }
    // Copying says so where the eye already is, for as long as the highlight
    // stays: nothing else would show that letting go did anything.
    if pane.selection.is_some_and(|s| s.done() && s.dragged()) {
        block = block.title_bottom(Line::styled(" copied ", m.theme.style(Role::Accent)));
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let live = pane.exited.is_none() && !m.pane_link().is_down();
    let mut links = flow::links(&pane.screen, pane.view_top(), inner.height);
    links.retain(flow::Link::is_broken);
    let widget = ScreenWidget::new(&pane.screen)
        .links(links)
        .show_cursor(live)
        .top(pane.view_top())
        .selection(pane.selection.and_then(|s| s.span()));
    frame.render_widget(widget, inner);

    // The real cursor goes where the child's is only while the child has the
    // keyboard, and only while its screen is what is showing: a blinking caret
    // in the pane while the arrows move the tree says the wrong thing about
    // where your typing will land.
    let cursor = pane
        .screen
        .cursor()
        .filter(|_| live && m.pane_locked && !pane.is_scrolled())
        .filter(|&(x, y)| x < inner.width && y < inner.height)
        .map(|(x, y)| Position::new(inner.x + x, inner.y + y));
    if let Some(at) = cursor {
        frame.set_cursor_position(at);
    }

    Some(Drawn { inner, cursor })
}

/// Nothing attached, and why. The layout the pane lives in is still measured,
/// so the tree is never designed against a full screen it will not get.
fn draw_empty(frame: &mut Frame, m: &Model, area: Rect) -> Drawn {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_set(m.caps.borders())
        .border_style(m.theme.style(Role::Edge))
        .title(" agent ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let dots = if m.caps.unicode { "…" } else { "..." };
    // The daemon that owns the row under the cursor: this machine's, or
    // another machine's by name (M3.21).
    let (lines, role): (Vec<String>, Role) = match (m.selected_link(), m.selected_host()) {
        (Link::Connecting, Some(host)) => (vec![format!("connecting to {host}{dots}")], Role::Dim),
        (Link::Down(reason), Some(host)) => (
            vec![
                format!("{host} unreachable: {reason}"),
                String::new(),
                format!("retrying{dots}"),
            ],
            Role::Warn,
        ),
        // The reason already names the host and the remedy.
        (Link::OutOfDate(reason), Some(_)) => (
            vec![reason.clone(), String::new(), format!("retrying{dots}")],
            Role::Warn,
        ),
        (link, _) => idle(m, link, dots),
    };
    let text: Vec<Line> = lines.into_iter().map(Line::from).collect();
    frame.render_widget(
        Paragraph::new(text)
            .style(m.theme.style(role))
            .wrap(ratatui::widgets::Wrap { trim: false }),
        inner,
    );
    Drawn {
        inner,
        cursor: None,
    }
}

/// The name of the other machine a session keyed `key` is on, or `None` for
/// this machine's.
fn pane_host(m: &Model, key: u64) -> Option<&str> {
    m.world
        .host(crate::hosts::ids::host_of(key))
        .map(|h| h.name.as_str())
}

/// What an empty pane says about this machine's daemon, or about a host that
/// is up.
fn idle(m: &Model, link: &Link, dots: &str) -> (Vec<String>, Role) {
    match link {
        Link::Connecting => (vec![format!("connecting to the daemon{dots}")], Role::Dim),
        Link::Up => match m.selected_session_status() {
            Some(crate::harness::PAST) => (
                vec![
                    "a saved conversation".into(),
                    String::new(),
                    format!("{} picks it up where it left off", m.open_key()),
                ],
                Role::Dim,
            ),
            Some(crate::harness::ELSEWHERE) => (
                vec![
                    "open in another window".into(),
                    String::new(),
                    "close it there to pick it up here".into(),
                ],
                Role::Dim,
            ),
            _ => (vec!["nothing attached".into()], Role::Dim),
        },
        // The reason is the whole message now. It used to be followed by
        // "start it in another terminal with / cargo daemon", which stopped
        // being true the moment the app started doing that itself — and would
        // have been read one line under "starting the background process".
        Link::Down(reason) | Link::OutOfDate(reason) => (
            vec![
                format!("daemon: {reason}"),
                String::new(),
                format!("retrying{dots}"),
            ],
            Role::Warn,
        ),
    }
}
