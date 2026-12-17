//! Modals, as trait objects (D2, Rule 2).
//!
//! Nebula has two parallel 17-arm matches over an `Overlay` enum — 1,870 lines
//! in one of them — and both must be edited for every new modal. Here the stack
//! is `Vec<Box<dyn Overlay>>` and **nothing anywhere matches on which overlay
//! it is**: closing, click-outside, drawing and measuring are all written once
//! against the trait. A new modal is one new file and one constructor, plus the
//! binding chain any new key costs — an `Action`, a label and a keymap entry.
//!
//! **Closing lives in exactly one place**, which is the point of the trait: Esc
//! is the overlay's own business (it returns [`OverlayOutcome::Close`]), the
//! hatch clears the stack in `update`, and a click outside is decided in
//! `update/mouse.rs` against the rect the last frame reported. No overlay
//! implements any of the three.
//!
//! `draw` takes `&self`, not the `&mut self` D2 sketched. Rule 1 is the reason:
//! the moment drawing may mutate, drawing absorbs logic, and an overlay is
//! exactly where that starts — a list that clamps its own scroll mid-draw is how
//! `ui.rs` got to 8,000 lines. Overlays change in `on_key` and nowhere else.

pub mod choose;
pub mod confirm;
pub mod form;
pub mod fuzzy;
pub mod help;
pub mod hours;
pub mod jump;
pub mod shelf;

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear};
use ratatui::Frame;

use crate::input::{Action, KeyChord};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

pub use choose::{Choice, Choose};
pub use confirm::Confirm;
pub use form::{Field, Form};
pub use help::Help;
pub use hours::Hours;
pub use jump::Jump;
pub use shelf::{Shelf, ShelfItem};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OverlayOutcome {
    /// Handled; the chain stops here.
    Consumed,
    /// Handled, and this overlay is finished. The router pops it.
    Close,
    /// Finished, and this is what it was for. The router pops it and runs the
    /// action through the same dispatch every key goes through — which is why
    /// jump needs no path of its own to move the cursor.
    Act(Action),
    /// Not mine — carry on down the chain.
    Pass,
}

pub trait Overlay {
    /// Shown in the frame's title bar, and what a test names it by.
    fn title(&self) -> &str;

    /// The only place an overlay may change. Effects go out the same door as
    /// everything else, so a confirm dialog needs no special path.
    fn on_key(&mut self, chord: KeyChord, fx: &mut Vec<Effect>) -> OverlayOutcome;

    /// Pasted text, for an overlay with a text field. The default drops it:
    /// replayed as keys a paste would fire whatever bindings its letters hit,
    /// which is the same reason the tree never sees one.
    ///
    /// Same signature and same outcomes as [`Overlay::on_key`], and settled by
    /// the same function, so a paste can close an overlay or finish it with an
    /// action exactly as a key can. They used to disagree, and an `Act` from a
    /// paste went nowhere at all.
    fn on_paste(&mut self, _text: &str, _fx: &mut Vec<Effect>) -> OverlayOutcome {
        OverlayOutcome::Consumed
    }

    /// Where this overlay wants to sit, given the whole screen.
    fn size_hint(&self, screen: Rect) -> Rect;

    /// The rect the last frame actually drew this overlay at.
    ///
    /// Rule 1's other half, for overlays: `draw` has `&self` and cannot record
    /// anything, so a list that needs to know how many rows it got — to page by
    /// the right amount, or to clamp a cursor — learns it here, after the
    /// frame, from the loop.
    ///
    /// **Returns whether that changed anything**, the same way the pane's
    /// `fit` does, because a change here means the frame that has just been
    /// drawn is already wrong. Without it a resize leaves the panel on screen
    /// with its old scroll until the next keypress.
    fn measured(&mut self, _area: Rect) -> bool {
        false
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps);
}

/// How wide a box asking for `width` will actually be drawn on this screen.
///
/// Its own function because an overlay that sizes itself to its own text has
/// to wrap that text at the width it is going to get, and the margin belongs
/// to [`centered`] rather than to every caller's arithmetic.
pub fn width_within(screen: Rect, width: u16) -> u16 {
    width.min(screen.width.saturating_sub(4)).max(1)
}

/// Centre a box of at most `width` × `height` in `screen`, leaving a margin so
/// the tree behind it stays visible at the edges — an overlay that fills the
/// screen reads as a new app rather than as something you are inside of.
pub fn centered(screen: Rect, width: u16, height: u16) -> Rect {
    let w = width_within(screen, width);
    let h = height.min(screen.height.saturating_sub(2)).max(1);
    Rect {
        x: screen.x + (screen.width.saturating_sub(w)) / 2,
        y: screen.y + (screen.height.saturating_sub(h)) / 2,
        width: w,
        height: h,
    }
}

/// The frame every overlay draws inside: the hole punched in whatever is
/// behind, the border, the title, and a footer saying how to leave.
///
/// One function rather than a `Block` each, so two overlays cannot end up
/// looking like two different applications — and so "Esc closes this" is
/// written once.
pub fn panel(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    caps: Caps,
    title: &str,
    hint: &str,
) -> Rect {
    frame.render_widget(Clear, area);
    let mut block = Block::default()
        .borders(Borders::ALL)
        .border_set(caps.borders())
        .border_style(theme.style(Role::Accent))
        .style(theme.base())
        .title(Span::styled(
            format!(" {title} "),
            theme.style(Role::Accent),
        ));
    if area.width as usize > hint.chars().count() + 4 {
        block = block.title_bottom(
            Line::from(vec![
                Span::raw(" "),
                Span::styled(hint.to_string(), theme.style(Role::Muted)),
                Span::raw(" "),
            ])
            .right_aligned(),
        );
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}
