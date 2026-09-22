//! Modals, as trait objects (D2, Rule 2).
//!
//! Nebula has two parallel 17-arm matches over an `Overlay` enum — 1,870 lines
//! in one of them — and both must be edited for every new modal. Here the stack
//! is `Vec<Box<dyn Overlay>>`, closing lives once in the router, and adding a
//! modal is one new file plus one constructor call.
//!
//! **Nothing implements this yet.** M3.7 builds help and jump; what exists at
//! M3.2 is the slot in the routing chain and the draw in the view, both of which
//! are asked on every key and every frame. A slot that is never exercised is a
//! slot that does not work, so `tests/overlay.rs` implements one and drives it.
//!
//! `draw` takes `&self`, not the `&mut self` D2 sketched. Rule 1 is the reason:
//! the moment drawing may mutate, drawing absorbs logic, and an overlay is
//! exactly where that starts — a list that clamps its own scroll mid-draw is how
//! `ui.rs` got to 8,000 lines. Overlays change in `on_key` and nowhere else.

use ratatui::layout::Rect;
use ratatui::Frame;

use crate::input::KeyChord;
use crate::msg::Effect;
use crate::theme::Theme;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverlayOutcome {
    /// Handled; the chain stops here.
    Consumed,
    /// Handled, and this overlay is finished. The router pops it.
    Close,
    /// Not mine — carry on down the chain.
    Pass,
}

pub trait Overlay {
    /// Shown in the frame's title bar, and what a test names it by.
    fn title(&self) -> &str;

    /// The only place an overlay may change. Effects go out the same door as
    /// everything else, so a confirm dialog needs no special path.
    fn on_key(&mut self, chord: KeyChord, fx: &mut Vec<Effect>) -> OverlayOutcome;

    /// Where this overlay wants to sit, given the whole screen.
    fn size_hint(&self, screen: Rect) -> Rect;

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme);
}
