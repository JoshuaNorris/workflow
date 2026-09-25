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
//!
//! **A click in the pane goes to the child too** (T2), under the same one
//! condition: only if it asked for mouse reports, in the spelling it asked
//! for. Nothing of ours wants a click in the pane — the tree's own click is
//! hit-tested out before we get here — so a click a child does not want is
//! simply dropped, as it always was.

use ratatui::layout::{Position, Rect};

use crate::input::{Key, Mouse, MouseKind};
use crate::model::Model;
use crate::msg::Effect;
use crate::term::screen::MouseReport;
use crate::term::{encode_click, encode_key, encode_wheel, ScreenView};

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
        MouseKind::Click => return click_on_pane(m, at, area, fx),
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

/// A click for the child: press and release, at the cell the pointer was over.
///
/// **Both halves go at once, and drag is not in scope.** The host terminal is
/// asked for mode 1000 (`main.rs`), which reports presses and releases and
/// never motion, so nothing can happen between the two: there is no drag to be
/// in the middle of and no way to learn of one. Sending them together is also
/// what stops a button being left down forever when the release lands over the
/// tree instead of the pane — a release routed by position would be dropped
/// there, and the child would still think the button was held.
///
/// The guess in that: that no child worth caring about does something on a
/// *held* button it does not do on a click. What would disprove it is a
/// program whose drag-select stops after one cell — Claude Code's own editor,
/// or `vim` with `mouse=a`, dragged across a few characters.
fn click_on_pane(m: &mut Model, at: Position, area: Rect, fx: &mut Vec<Effect>) {
    if m.link.is_down() {
        return;
    }
    // A child that has gone is told nothing, as for the wheel.
    let Some(p) = m.pane.as_mut().filter(|p| p.exited.is_none()) else {
        return;
    };
    // Scrolled back, the rows under the pointer are history: the child's live
    // screen holds something else at that row, and a click reported there puts
    // its cursor where nobody pointed. Come back to live — the same thing
    // typing does — and let the next click be the real one.
    if p.is_scrolled() {
        p.to_live();
        return;
    }
    let mode = p.screen.mouse_mode();
    // The pane's own coordinates: `area` is the inside of the border, and the
    // child's screen is exactly that size, so its top-left cell is (0, 0).
    let (col, row) = (at.x - area.x, at.y - area.y);
    for press in [true, false] {
        if let Some(bytes) = encode_click(press, col, row, mode) {
            fx.push(Effect::PaneWrite(bytes));
        }
    }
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
