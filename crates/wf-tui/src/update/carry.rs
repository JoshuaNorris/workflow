//! Moving a session to another machine (M3.29).
//!
//! The app only asks. This machine's daemon does the moving, so it goes on
//! with the app closed, and the row turning up on the other machine is the
//! same news as any other row.

use wf_core::proto::{Carried, Carry, EntityId, Request};

use super::agent::{say, selected};
use crate::harness::ELSEWHERE;
use crate::hosts::ids::{host_of, untag, LOCAL};
use crate::input::Action;
use crate::model::tree::NodeKind;
use crate::model::Model;
use crate::msg::Effect;
use crate::overlay::{Choice, Choose};

const TITLE: &str = "move to another machine";

/// The session the cursor is on and the project it is in, if it can be moved;
/// otherwise why not has been said.
fn movable(m: &mut Model) -> Option<(EntityId, EntityId)> {
    let Some(session) = selected(m, NodeKind::Session) else {
        say(m, TITLE, "Select a session first.");
        return None;
    };
    let why = match m.selected_session_status() {
        Some(ELSEWHERE) => {
            "That conversation is open in another window. Close it there, and it can be moved."
        }
        Some(wf_core::status::RUNNING) => {
            "That session is still working. Let it finish, then move it."
        }
        _ => match m.world.parent_of(session) {
            Some(parent) if m.world.project(parent).is_some() => return Some((session, parent)),
            _ => {
                "That session runs in a checkout of its own. Only one in the project's own \
                 folder can be moved."
            }
        },
    };
    say(m, TITLE, why);
    None
}

/// Ask where: the other machines with a copy of this session's project.
pub fn choose(m: &mut Model) {
    let Some((session, project)) = movable(m) else {
        return;
    };
    let copies: Vec<EntityId> = m
        .world
        .copies(project)
        .into_iter()
        .filter(|copy| host_of(copy.0) != host_of(session.0))
        .collect();
    if copies.is_empty() {
        return say(
            m,
            TITLE,
            "No other machine has a copy of this project. If one does, say so first with \
             \"same project as one on another machine\".",
        );
    }
    let items = machines(m, &copies, Action::MoveTo);
    m.overlays
        .push(Box::new(Choose::new("move it to which machine?", items, 0)));
}

/// Move the session the cursor is on to this copy of its project.
pub fn to(m: &mut Model, copy: EntityId, fx: &mut Vec<Effect>) {
    // Asked again: it may have started working while the list was open.
    let Some((session, project)) = movable(m) else {
        return;
    };
    let (Some(from), Some(to)) = (m.world.copy_of(project), m.world.copy_of(copy)) else {
        return say(m, TITLE, "That copy of the project is no longer there.");
    };
    let machine = called(&to.machine).to_string();
    fx.push(Effect::Send(Request::Carry(Carry {
        from,
        session: untag(session),
        to,
    })));
    say(
        m,
        TITLE,
        format!(
            "Moving it to {machine}. This can take a few minutes, and you can carry on. Leave \
             that session alone until it has gone."
        ),
    );
}

/// It is there.
pub fn carried(m: &mut Model, done: &Carried) {
    let mut what = format!("The session is on {} now.", called(&done.machine));
    if !done.left.is_empty() {
        what.push_str(" Not everything went with it:");
        for left in &done.left {
            what.push_str("\n- ");
            what.push_str(left);
        }
    }
    // In place of "moving it", when that is still up.
    if m.overlays.last().is_some_and(|top| top.title() == TITLE) {
        m.overlays.pop();
    }
    say(m, TITLE, what);
}

fn called(machine: &str) -> &str {
    if machine.is_empty() {
        "this machine"
    } else {
        machine
    }
}

/// A row for the machine each of these copies is on, for choosing one. A
/// machine that is down or out of date is shown with its reason, and cannot be
/// chosen.
pub(super) fn machines(m: &Model, copies: &[EntityId], act: fn(u64) -> Action) -> Vec<Choice> {
    let row = |copy: &EntityId| {
        let (label, trouble, note) = match host_of(copy.0) {
            LOCAL => {
                let down = m.link.is_down();
                ("here".to_string(), down, if down { "offline" } else { "" })
            }
            host => {
                let line = m.world.host(host);
                (
                    line.map_or_else(String::new, |l| l.name.clone()),
                    line.is_none_or(|l| l.trouble().is_some()),
                    line.map_or("", |l| l.state().words()),
                )
            }
        };
        Choice {
            label,
            note: note.to_string(),
            act: (!trouble).then_some(act(copy.0)),
        }
    };
    copies.iter().map(row).collect()
}
