//! Drawing the agent pane: a border, the screen inside it, and what it is.
//!
//! The border's title names the program; its bottom edge says when the program
//! has exited, so a pane that has stopped changing never looks like a pane
//! that is merely quiet.

use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::model::Model;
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
        Role::Dim
    };
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_style(m.theme.style(edge))
        .title(Span::styled(
            format!(" {} ", pane.title),
            m.theme.style(Role::Muted),
        ));
    if let Some(code) = pane.exited {
        let text = match code {
            Some(code) => format!(" exited with code {code} "),
            None => " exited ".to_string(),
        };
        block = block.title_bottom(Line::styled(text, m.theme.style(Role::Warn)).right_aligned());
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let live = pane.exited.is_none();
    frame.render_widget(ScreenWidget::new(&pane.screen).show_cursor(live), inner);

    // The real cursor goes where the child's is only while the child has the
    // keyboard: a blinking caret in the pane while the arrows move the tree
    // says the wrong thing about where your typing will land.
    let cursor = pane
        .screen
        .cursor()
        .filter(|_| live && m.pane_locked)
        .filter(|&(x, y)| x < inner.width && y < inner.height)
        .map(|(x, y)| Position::new(inner.x + x, inner.y + y));
    if let Some(at) = cursor {
        frame.set_cursor_position(at);
    }

    Some(Drawn { inner, cursor })
}

/// Nothing attached. The layout the pane lives in is still measured, so the
/// tree is never designed against a full screen it will not get.
fn draw_empty(frame: &mut Frame, m: &Model, area: Rect) -> Drawn {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(m.theme.style(Role::Dim))
        .title(" agent ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new("nothing attached").style(m.theme.style(Role::Dim)),
        inner,
    );
    Drawn {
        inner,
        cursor: None,
    }
}
