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
//! simply dropped, as it always was, and it changes nothing of ours either.
//!
//! What a click is **not**, all of it deliberate and none of it tested by a
//! machine, so a hand-tester knows what to expect:
//!
//! * **Left only.** `input/chord.rs` keeps `Down(Left)` and drops the right and
//!   middle buttons, so htop's right-click menu and vim's middle-click paste do
//!   nothing through the pane. Left is what click-to-place-cursor needs, which
//!   is the gesture T2 was raised for; the other two can follow when something
//!   actually wants them, and each is one arm of a `match`.
//! * **Shift, alt and ctrl are carried** (T25), in the button number, which is
//!   where xterm puts them. They were not, until the input layer grew a field
//!   to hold them, and a Ctrl+click reached the child as an ordinary click.
//! * **A child that asked for 1002 or 1003 is told exactly what a 1000 child is
//!   told.** It asked to hear the pointer move, with a button or without, and it
//!   hears clicks only — we never ask the host terminal for motion, so there is
//!   nothing to pass on. It is given less than it asked for, and that is worth
//!   knowing before blaming the child.
//! * **Double click is neither claimed nor tested.** Two clicks make two real
//!   press/release pairs with the real time between them, which is all any
//!   child uses to recognise one, so it is expected to work — expected, not
//!   demonstrated, and it is the first thing anyone will try in Claude Code.

use ratatui::layout::{Position, Rect};

use crate::input::{Key, Mods, Mouse, MouseKind};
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
    // A project is held, and a click would move the cursor off it: Enter and
    // Esc are the two ways to be done, and the mouse is neither.
    if m.reordering.is_some() {
        return;
    }
    if let Some(area) = m.layout.pane_viewport.filter(|r| r.contains(at)) {
        on_pane(m, event, at, area, fx);
    } else if let Some(area) = m.layout.tree_viewport.filter(|r| r.contains(at)) {
        // No modifiers here, and none wanted: the tree's own gestures mean the
        // same thing with Ctrl down, and nothing is being reported to anybody.
        on_tree(m, event.kind, at, area, fx);
    }
}

fn on_pane(m: &mut Model, event: Mouse, at: Position, area: Rect, fx: &mut Vec<Effect>) {
    let up = match event.kind {
        MouseKind::WheelUp => true,
        MouseKind::WheelDown => false,
        MouseKind::Click => return click_on_pane(m, event.mods, at, area, fx),
    };
    let online = !m.pane_link().is_down();
    let Some(p) = &mut m.pane else { return };
    // A child that has gone, or cannot be reached, is told nothing; its last
    // screen can still be scrolled.
    let live = online && p.exited.is_none();

    let mode = p.screen.mouse_mode();
    if live && mode.report != MouseReport::Off {
        p.to_live();
        let (col, row) = (at.x - area.x, at.y - area.y);
        if let Some(bytes) = encode_wheel(up, col, row, event.mods, mode) {
            for _ in 0..WHEEL_LINES {
                fx.push(Effect::PaneWrite(bytes.clone()));
            }
        }
        return;
    }
    // From here down nothing is a mouse report any more, so what was held is
    // dropped on purpose (T25): a Shift+wheel is not a reason to send the
    // child Shift+Down, and our own history scrolls the same however the wheel
    // was turned.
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
/// **Both halves go at once, and drag is not in scope.** Not because a release
/// is unreported — the host terminal is asked for mode 1000, which does report
/// one — but because `input/chord.rs` drops `MouseEventKind::Up` along with
/// every drag and move, so `update` is never told a button came back up. A
/// release is therefore ours to invent or not at all, and there is nothing to
/// invent it from: without motion reporting nothing can happen between the two
/// halves anyway. Sending them together is also what stops a button being left
/// down forever — a release routed by position would be dropped the moment it
/// landed over the tree, and the child would still think the button was held.
///
/// **One write, not two.** Two `PaneWrite`s are two `Input` frames, and two
/// frames can come apart: `Input` is kept only while connected, so a link drop
/// between them would discard the release, and the queue in front of the child
/// refuses a frame whole, so a full one could take the press and refuse the
/// release. Either leaves the button held, which is the exact thing sending
/// both at once exists to prevent.
///
/// The guess in all of it: that no child worth caring about does something on a
/// *held* button it does not do on a click. What would disprove it is a
/// program whose drag-select stops after one cell — Claude Code's own editor,
/// or `vim` with `mouse=a`, dragged across a few characters.
///
/// **What was held is carried** (T25), into the button number of both halves.
/// It used not to be, and that was the one thing here that was *wrong* rather
/// than merely absent: a Ctrl+click — the open-a-link gesture in every
/// terminal, so hit by accident rather than sought out — reached the child as
/// an ordinary click, and the child did the ordinary thing. Nothing of ours
/// reads `mods`; it exists so the report can be true.
fn click_on_pane(m: &mut Model, mods: Mods, at: Position, area: Rect, fx: &mut Vec<Effect>) {
    if m.pane_link().is_down() {
        return;
    }
    // A child that has gone is told nothing, as for the wheel.
    let Some(p) = m.pane.as_mut().filter(|p| p.exited.is_none()) else {
        return;
    };
    let mode = p.screen.mouse_mode();
    // Asked first, and nothing below it happens without it. A click into a
    // plain shell was inert before T2 and stays inert: in particular it must
    // not cancel scrollback, which the wheel does not do either, and which
    // would throw away where somebody was reading because they clicked in the
    // window they were reading.
    if mode.report == MouseReport::Off {
        return;
    }
    // Scrolled back, the rows under the pointer are history: the child's live
    // screen holds something else at that row, and a click reported there puts
    // its cursor where nobody pointed. Come back to live — the same thing
    // typing does — and let the next click be the real one.
    if p.is_scrolled() {
        p.to_live();
        return;
    }
    // The pane's own coordinates: `area` is the inside of the border, and the
    // child's screen is exactly that size, so its top-left cell is (0, 0).
    let (col, row) = (at.x - area.x, at.y - area.y);
    let (Some(mut click), Some(release)) = (
        encode_click(true, col, row, mods, mode),
        encode_click(false, col, row, mods, mode),
    ) else {
        // Past what the legacy encodings can say. Half a click is worse than
        // none, so neither half goes.
        return;
    };
    click.extend_from_slice(&release);
    fx.push(Effect::PaneWrite(click));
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
