//! `Action` in, mutation out.
//!
//! The one function in the crate allowed to hold `&mut Model`. It takes no
//! `Frame`, no `Rect` and no terminal — which is why the whole UI can be driven
//! from a test with a list of keys.
//!
//! M3.2 gives this an `&mut Vec<Effect>` and splits it per subject; there is
//! nothing to emit yet, so it does not pretend to have one.

use crate::input::Action;
use crate::model::Model;

pub fn update(m: &mut Model, action: Action) {
    match action {
        Action::SelectNext => m.tree.select_next(),
        Action::SelectPrev => m.tree.select_prev(),
        Action::SelectFirst => m.tree.select_first(),
        Action::SelectLast => m.tree.select_last(),
        Action::PageDown => m.tree.select_page(1, m.tree_height),
        Action::PageUp => m.tree.select_page(-1, m.tree_height),
        Action::Collapse => m.tree.collapse_or_parent(),
        Action::Expand => m.tree.expand_or_child(),
        Action::Toggle => m.tree.toggle(),
        Action::Quit => m.quit = true,
    }
    // Selection moves are what push the viewport around, so follow it here as
    // well as after the frame: otherwise a move past the bottom edge shows one
    // stale frame before the scroll catches up.
    m.tree.clamp_scroll(m.tree_height);
}
