//! Every action, dispatched. One `match`, and the only one in the crate.
//!
//! Named for the tree because that is what most of them move; the two that open
//! an overlay go straight through to `update/overlay.rs` rather than being
//! matched somewhere else, so there stays exactly one place to look up what a
//! key does.

use crate::input::Action;
use crate::model::Model;
use crate::msg::{Effect, Repaint};
use crate::overlay::Confirm;

use super::{agent, carry, hours, overlay, pane, projects};
use crate::model::time::TimeView;

pub fn apply(m: &mut Model, action: Action, fx: &mut Vec<Effect>) {
    match action {
        Action::SelectNext => m.tree.select_next(),
        Action::SelectPrev => m.tree.select_prev(),
        Action::Collapse => m.tree.collapse_or_parent(),
        Action::CollapseAll => m.tree.collapse_all(),
        Action::ExpandAll => m.tree.expand_all(),
        Action::Toggle => m.tree.toggle(),
        Action::Open => {
            // A conversation with nothing running is picked up, or explained; a
            // running one takes the keyboard; a project unfolds, and steps in
            // once it is open.
            if !agent::pick_up(m, fx) && !pane::lock(m) {
                m.tree.expand_or_child();
            }
        }
        Action::PageUp => pane::page(m, true, fx),
        Action::PageDown => pane::page(m, false, fx),
        // Esc on a pane scrolled back is "take me back", not "quit": the wheel
        // puts people in history without their deciding to, and an app that
        // exits on the key they reach for to get out of it is a trap.
        // And when it is "quit", it asks first: the key is also the one people
        // press to dismiss things, so one stray Esc should not end the app.
        Action::Quit => {
            if !pane::to_live(m) {
                m.overlays.push(Box::new(Confirm::ask(
                    "quit",
                    "Quit? Anything running in the background keeps running.",
                    Effect::Quit,
                )));
            }
        }
        // The loop owns the terminal, so all this can do is say so. The same
        // effect a resize raises, and the same code carries both out; the key
        // is the one that tries hardest, because it is somebody saying the
        // screen is wrong rather than the host mentioning it moved.
        Action::Redraw => fx.push(Effect::Repaint(Repaint::Everything)),
        Action::Help => overlay::help(m),
        Action::Jump => overlay::jump(m),
        Action::NewTask => agent::new_task(m),
        Action::Prompt => agent::prompt(m),
        Action::Archive => agent::archive(m, fx),
        Action::Unarchive => projects::unarchive(m, fx),
        Action::Waiting => agent::toggle_waiting(m, fx),
        Action::Mute => agent::toggle_muted(m, fx),
        Action::Later => projects::toggle_later(m, fx),
        Action::Priority => projects::toggle_priority(m, fx),
        Action::Elsewhere => projects::toggle_elsewhere(m, fx),
        Action::Time => hours::show(m, TimeView::today(wf_core::clock::now()), fx),
        Action::ShowTime(view) => hours::show(m, view, fx),
        Action::AddProject => projects::add(m),
        Action::Forget => projects::forget(m),
        Action::ToggleIsolated => agent::toggle_isolated(m),
        Action::SetAccount => agent::set_account(m),
        Action::StopDaemon => projects::stop_daemon(m),
        Action::Reorder => projects::pick_up(m),
        Action::ReorderUp => projects::shift(m, false),
        Action::ReorderDown => projects::shift(m, true),
        Action::ReorderPlace => projects::place(m, fx),
        Action::ReorderCancel => projects::put_back(m),
        Action::Select(key) => overlay::select(m, key),
        Action::Link => agent::link(m),
        Action::Unlink => agent::unlink(m),
        Action::LinkTo(other) => agent::link_to(m, wf_core::proto::EntityId(other)),
        Action::MoveSession => carry::choose(m),
        Action::MoveTo(copy) => carry::to(m, wf_core::proto::EntityId(copy), fx),
        Action::RunOn(copy) => agent::new_task_on(m, wf_core::proto::EntityId(copy)),
    }
    // Selection moves are what push the viewport around, so follow it here as
    // well as after the frame: otherwise a move past the bottom edge shows one
    // stale frame before the scroll catches up.
    m.tree.clamp_scroll(m.tree_height);
    // And the pane follows the selection to whichever session it lands on.
    pane::follow(m, fx);
}
