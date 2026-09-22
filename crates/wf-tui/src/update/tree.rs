//! The tree's actions.

use crate::input::Action;
use crate::model::Model;
use crate::msg::Effect;

use super::pane;

pub fn apply(m: &mut Model, action: Action, fx: &mut Vec<Effect>) {
    match action {
        Action::SelectNext => m.tree.select_next(),
        Action::SelectPrev => m.tree.select_prev(),
        Action::Collapse => m.tree.collapse_or_parent(),
        Action::Expand => m.tree.expand_or_child(),
        Action::CollapseAll => m.tree.collapse_all(),
        Action::ExpandAll => m.tree.expand_all(),
        Action::Toggle => m.tree.toggle(),
        Action::Open => {
            if !pane::lock(m) {
                m.tree.toggle();
            }
        }
        Action::PageUp => pane::page(m, true, fx),
        Action::PageDown => pane::page(m, false, fx),
        // Esc on a pane scrolled back is "take me back", not "quit": the wheel
        // puts people in history without their deciding to, and an app that
        // exits on the key they reach for to get out of it is a trap.
        Action::Quit => {
            if !pane::to_live(m) {
                fx.push(Effect::Quit);
            }
        }
    }
    // Selection moves are what push the viewport around, so follow it here as
    // well as after the frame: otherwise a move past the bottom edge shows one
    // stale frame before the scroll catches up.
    m.tree.clamp_scroll(m.tree_height);
    // And the pane follows the selection to whichever session it lands on.
    pane::follow(m, fx);
}
