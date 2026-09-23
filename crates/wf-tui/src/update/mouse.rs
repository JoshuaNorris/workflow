//! The wheel and the click: where they land decides what they mean.
//!
//! Hit-tested against the last frame's layout, which is the one the user was
//! pointing at. Nothing here needs the mouse to be the only way: every mouse
//! action has a key that does the same (X6).
//!
//! **The wheel over the pane is three-way** (L3 D6), because what "scroll"
//! means depends on what is running:
//!
//! | the child                                | the wheel                   |
//! |------------------------------------------|-----------------------------|
//! | asked for mouse reports (Claude Code, htop) | is reported to it        |
//! | is on the alternate screen (less, vim)   | becomes up and down arrows  |
//! | is a plain shell                         | scrolls our own history     |
//!
//! The first row is the one that bites: arrows sent to Claude Code cycle its
//! prompt history instead of scrolling anything. And it holds whether or not
//! the pane has the keyboard — scrolling is not typing.

use ratatui::layout::{Position, Rect};

use crate::input::{Key, Mouse, MouseKind};
use crate::model::Model;
use crate::msg::Effect;
use crate::term::screen::MouseReport;
use crate::term::{encode_key, encode_wheel, ScreenView};

use super::pane;

/// Lines per notch of the wheel, the same three most terminals scroll.
pub const WHEEL_LINES: u16 = 3;

pub fn mouse(m: &mut Model, event: Mouse, fx: &mut Vec<Effect>) {
    let at = Position::new(event.col, event.row);
    // An overlay owns the screen while it is up. A click outside it closes it
    // — the same gesture every dialog everywhere answers to — and everything
    // else is swallowed, because scrolling the tree behind a modal you cannot
    // see is not a thing anyone meant to do. Decided here rather than in the
    // trait so no overlay can forget to.
    if let Some(&top) = m.layout.overlay.as_ref().filter(|_| !m.overlays.is_empty()) {
        if event.kind == MouseKind::Click && !top.contains(at) {
            m.overlays.pop();
        }
        return;
    }
    if !m.overlays.is_empty() {
        return;
    }
    if let Some(area) = m.layout.pane_viewport.filter(|r| r.contains(at)) {
        on_pane(m, event.kind, at, area, fx);
    } else if let Some(area) = m.layout.tree_viewport.filter(|r| r.contains(at)) {
        on_tree(m, event.kind, at, area, fx);
    }
}

fn on_pane(m: &mut Model, kind: MouseKind, at: Position, area: Rect, fx: &mut Vec<Effect>) {
    let up = match kind {
        MouseKind::WheelUp => true,
        MouseKind::WheelDown => false,
        MouseKind::Click => return,
    };
    let online = !m.link.is_down();
    let Some(p) = &mut m.pane else { return };
    // A child that has gone, or cannot be reached, is told nothing; its last
    // screen can still be scrolled.
    let live = online && p.exited.is_none();

    let mode = p.screen.mouse_mode();
    if live && mode.report != MouseReport::Off {
        p.to_live();
        let (col, row) = (at.x - area.x, at.y - area.y);
        if let Some(bytes) = encode_wheel(up, col, row, mode) {
            for _ in 0..WHEEL_LINES {
                fx.push(Effect::PaneWrite(bytes.clone()));
            }
        }
        return;
    }
    if live && p.screen.alt_screen() {
        let arrow = if up { Key::Up } else { Key::Down };
        if let Some(bytes) = encode_key(arrow.into(), p.screen.input_modes()) {
            fx.push(Effect::PaneWrite(bytes.repeat(WHEEL_LINES as usize)));
        }
        return;
    }
    let lines = WHEEL_LINES as i64;
    pane::scroll(m, if up { -lines } else { lines }, fx);
}

/// The wheel moves the list; a click selects the row under it, and the pane
/// follows the selection as it does for the arrows.
fn on_tree(m: &mut Model, kind: MouseKind, at: Position, area: Rect, fx: &mut Vec<Effect>) {
    match kind {
        MouseKind::WheelUp => m.tree.scroll_by(-(WHEEL_LINES as isize), m.tree_height),
        MouseKind::WheelDown => m.tree.scroll_by(WHEEL_LINES as isize, m.tree_height),
        MouseKind::Click => {
            let index = m.tree.scroll() + (at.y - area.y) as usize;
            m.tree.select_row(index);
            m.tree.clamp_scroll(m.tree_height);
        }
    }
    pane::follow(m, fx);
}
