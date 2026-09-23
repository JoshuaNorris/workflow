//! Top-level layout only.
//!
//! **Rule 1: `view` takes `&Model`, never `&mut`.** Everything the frame
//! measures and the model needs back — the tree viewport, the agent pane's rect,
//! the desired cursor position — leaves through `LayoutReport`, which the loop
//! applies *after* the frame. Nebula's `draw(f, app: &mut App)` is why its
//! `ui.rs` is 8,085 lines: once drawing may mutate, drawing absorbs logic. This
//! signature is the whole defence.

mod footer;
mod pane;
mod tree;

use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::Frame;

use crate::model::Model;

/// What the frame measured. Grows; never shrinks back into the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutReport {
    /// The rows area of the tree pane, borders excluded.
    pub tree_viewport: Option<Rect>,
    /// The agent pane's inner rect — the reason the report exists at all: a
    /// PTY must be resized from a measured rect, after the frame, never during
    /// it.
    pub pane_viewport: Option<Rect>,
    /// Where the host cursor was placed, if anywhere. Only ever inside the pane,
    /// and only while the pane has the keyboard.
    pub cursor: Option<Position>,
    /// Where the topmost overlay was drawn. What a click is tested against to
    /// decide whether it landed outside — and the rect the overlay itself is
    /// told about afterwards, so it can size its own paging.
    pub overlay: Option<Rect>,
}

pub fn view(frame: &mut Frame, m: &Model, out: &mut LayoutReport) {
    let area = frame.area();
    let [body, footer] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);

    let tree_width = tree_width(body.width);
    let [tree_area, pane_area] =
        Layout::horizontal([Constraint::Length(tree_width), Constraint::Min(0)]).areas(body);

    out.tree_viewport = Some(tree::draw(frame, m, tree_area));
    let pane = pane::draw(frame, m, pane_area);
    out.pane_viewport = pane.as_ref().map(|p| p.inner);
    out.cursor = pane.and_then(|p| p.cursor);
    footer::draw(frame, m, footer);
    out.overlay = draw_overlays(frame, m, area);
}

/// Bottom of the stack first, so the topmost overlay is the one you see and the
/// one the router hands keys to. Returns the topmost one's rect, which is the
/// only one anything downstream cares about: it is the only one that can be
/// clicked, and the only one that gets keys.
fn draw_overlays(frame: &mut Frame, m: &Model, screen: Rect) -> Option<Rect> {
    let mut top = None;
    for overlay in &m.overlays {
        let area = overlay.size_hint(screen);
        overlay.draw(frame, area, &m.theme, m.caps);
        top = Some(area);
    }
    top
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
