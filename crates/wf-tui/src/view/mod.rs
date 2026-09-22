//! Top-level layout only.
//!
//! **Rule 1: `view` takes `&Model`, never `&mut`.** Everything the frame
//! measures and the model needs back — the tree viewport now, the agent pane's
//! rect and the desired cursor position later — leaves through `LayoutReport`,
//! which the loop applies *after* the frame. Nebula's `draw(f, app: &mut App)`
//! is why its `ui.rs` is 8,085 lines: once drawing may mutate, drawing absorbs
//! logic. This signature is the whole defence.

mod footer;
mod tree;

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use crate::model::Model;
use crate::theme::Role;

/// What the frame measured. Grows; never shrinks back into the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutReport {
    /// The rows area of the tree pane, borders excluded.
    pub tree_viewport: Option<Rect>,
    /// The agent pane's inner rect. Nothing renders here until M3.3, but it is
    /// already the reason the report exists: a PTY must be resized from a
    /// measured rect, after the frame, never during it.
    pub pane_viewport: Option<Rect>,
}

pub fn view(frame: &mut Frame, m: &Model, out: &mut LayoutReport) {
    let area = frame.area();
    let [body, footer] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);

    let tree_width = tree_width(body.width);
    let [tree_area, pane_area] =
        Layout::horizontal([Constraint::Length(tree_width), Constraint::Min(0)]).areas(body);

    out.tree_viewport = Some(tree::draw(frame, m, tree_area));
    out.pane_viewport = draw_pane_placeholder(frame, m, pane_area);
    footer::draw(frame, m, footer);
    draw_overlays(frame, m, area);
}

/// Bottom of the stack first, so the topmost overlay is the one you see and the
/// one the router hands keys to. Empty until M3.7 — the loop is here now so the
/// stack is drawn wherever it is asked, rather than growing a second place that
/// also has to know about overlays.
fn draw_overlays(frame: &mut Frame, m: &Model, screen: Rect) {
    for overlay in &m.overlays {
        overlay.draw(frame, overlay.size_hint(screen), &m.theme);
    }
}

/// The tree gets about a third, within reason — and on a terminal too narrow to
/// hold both it gets everything, because half a tree beside a four-column pane
/// helps nobody.
fn tree_width(total: u16) -> u16 {
    if total < 56 {
        return total;
    }
    (total * 34 / 100).clamp(26, 46)
}

/// M3.3 replaces this with `ScreenWidget`. It is here now so the layout it has
/// to live in is settled, and so the tree is not being designed against a full
/// screen it will never get.
fn draw_pane_placeholder(frame: &mut Frame, m: &Model, area: Rect) -> Option<Rect> {
    if area.width < 4 {
        return None;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(m.theme.style(Role::Dim))
        .title(" agent ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(
        Paragraph::new("the agent pane lands at M3.3").style(m.theme.style(Role::Dim)),
        inner,
    );
    Some(inner)
}
