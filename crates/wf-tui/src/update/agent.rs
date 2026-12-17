//! Starting a task, saying something to one, and putting one away.
//!
//! Three actions, and all three are the same shape: work out what the cursor
//! means, then open an overlay that turns some typing into one request. Nothing
//! here knows what a harness is beyond the id it was handed — the daemon
//! decides what "start" launches.
//!
//! **Where the cursor is, is what the action is about.** A session's parent is
//! where a new task goes, so pressing "new task" on a session starts a sibling
//! rather than refusing. That is the reading that needs no explanation.

use wf_core::proto::{EntityId, Request};

use crate::harness::{ELSEWHERE, PAST, RECLAIM, START_AGAIN};
use crate::hosts::ids::{host_of, LOCAL};
use crate::input::Action;
use crate::model::tree::{NodeId, NodeKind};
use crate::model::Model;
use crate::msg::Effect;
use crate::overlay::{Choice, Choose, Confirm, Field, Form};

/// `n`: start an agent in the project and ask it for something.
///
/// **A branch of its own is asked for only by a project that was set up for
/// it.** Everywhere else a task runs in the project's own folder and there is
/// one question; a second one about branches is a question most people have no
/// answer to.
pub fn new_task(m: &mut Model) {
    let Some(parent) = work_in(m) else {
        return say(m, "new task", "There is nowhere to start one yet.");
    };
    let copies = m.world.copies(parent);
    if copies.len() > 1 {
        return where_to_run(m, &copies);
    }
    task_form(m, parent);
}

/// A new task in a project on more than one machine starts by asking which
/// (M3.27). Only machines with a copy are offered; one that is down or out of
/// date is shown greyed with its reason, and cannot be chosen. The cursor
/// starts on the machine of the session it was on, else the one used last,
/// else the copy the entry is listed as.
fn where_to_run(m: &mut Model, copies: &[wf_core::proto::EntityId]) {
    let items: Vec<Choice> = copies
        .iter()
        .map(|copy| {
            let host = host_of(copy.0);
            let (label, trouble, note) = if host == LOCAL {
                let down = m.link.is_down();
                (
                    "here".to_string(),
                    down,
                    if down { "offline" } else { "" }.to_string(),
                )
            } else {
                let line = m.world.host(host);
                let name = line.map_or_else(String::new, |l| l.name.clone());
                let trouble = line.is_none_or(|l| l.trouble().is_some());
                let note = line.map_or("", |l| l.state().words()).to_string();
                (name, trouble, note)
            };
            Choice {
                label,
                note,
                act: (!trouble).then_some(Action::RunOn(copy.0)),
            }
        })
        .collect();
    let on_session = selected(m, NodeKind::Session).map(|s| host_of(s.0));
    let want = on_session.or_else(|| m.world.last_machine(copies[0]));
    let start = want
        .and_then(|h| copies.iter().position(|c| host_of(c.0) == h))
        .unwrap_or(0);
    m.overlays
        .push(Box::new(Choose::new("where should it run?", items, start)));
}

/// The chosen copy of a linked project: remembered as the machine to offer
/// first next time, then the usual question.
pub fn new_task_on(m: &mut Model, copy: wf_core::proto::EntityId) {
    if m.world.project(copy).is_none() {
        return say(
            m,
            "new task",
            "That copy of the project is no longer there.",
        );
    }
    m.world.ran_on(copy);
    task_form(m, copy);
}

/// "Same project as…" (M3.27): the projects on other machines this one could
/// be a copy of, likely ones first. On a project already linked, the same
/// list plus a last choice to tell its copies apart again — so a third
/// machine's copy can be added to two already linked, and a split is never
/// one stray key away.
pub fn link(m: &mut Model) {
    let Some(project) = super::projects::project_of(m) else {
        return say(m, "same project", "There is no project here yet.");
    };
    let linked = m.world.copies(project).len() > 1;
    let mut items: Vec<Choice> = m
        .world
        .link_candidates(project)
        .into_iter()
        .filter_map(|id| {
            let p = m.world.project(id)?;
            Some(Choice {
                label: p.name.clone(),
                note: m.world.machine_of(id).unwrap_or("here").to_string(),
                act: Some(Action::LinkTo(id.0)),
            })
        })
        .collect();
    if linked {
        items.push(Choice {
            label: "tell its copies apart".to_string(),
            note: "list each machine's on its own".to_string(),
            act: Some(Action::Unlink),
        });
    } else if items.is_empty() {
        return say(
            m,
            "same project",
            "There is no project on another machine it could be a copy of.",
        );
    }
    m.overlays
        .push(Box::new(Choose::new("same project as…", items, 0)));
}

/// Tell the copies of the linked project the cursor is in apart again.
pub fn unlink(m: &mut Model) {
    let Some(project) = super::projects::project_of(m) else {
        return;
    };
    m.world.unlink(project);
    m.rebuild_tree();
}

/// Link the project the cursor is in to `other`.
pub fn link_to(m: &mut Model, other: wf_core::proto::EntityId) {
    let Some(project) = super::projects::project_of(m) else {
        return;
    };
    if !m.world.link(project, other) {
        return say(
            m,
            "same project",
            "Those two can't be one project: they would put two of one machine's projects \
             together.",
        );
    }
    m.rebuild_tree();
}

/// The usual question for a new task, in this project or checkout.
fn task_form(m: &mut Model, parent: wf_core::proto::EntityId) {
    let isolated = m.world.project(parent).is_some_and(|p| p.isolated);
    let mut fields = Vec::new();
    if isolated {
        fields.push(Field::new(
            "branch — leave blank to work in the project itself",
        ));
    }
    fields.push(Field::new("what should it do?"));
    let form = Form::new("new task", fields, move |values| {
        let (branch, prompt) = if isolated {
            (values.first(), values.get(1))
        } else {
            (None, values.first())
        };
        let branch = branch.map(|b| b.trim().to_string()).unwrap_or_default();
        let prompt = prompt.map(|p| p.trim().to_string()).unwrap_or_default();
        Some(Effect::Send(Request::Start {
            parent,
            branch: (!branch.is_empty()).then_some(branch),
            prompt,
        }))
    });
    m.overlays.push(Box::new(form));
}

/// Enter on a conversation with nothing attached to it. True when it was one.
///
/// A saved one is picked up on the spot — no question first, because nothing
/// is lost by it: it starts a session of its own, and the row it came from
/// becomes that session. One open in another window is explained instead.
pub fn pick_up(m: &mut Model, fx: &mut Vec<Effect>) -> bool {
    let Some(session) = selected(m, NodeKind::Session) else {
        return false;
    };
    match m.selected_session_status() {
        Some(PAST) => {
            fx.push(Effect::Send(Request::StartAgain { session }));
            true
        }
        Some(ELSEWHERE) => {
            say(
                m,
                "open elsewhere",
                "That conversation is open in another window. Close it there, \
                 and it can be picked up here.",
            );
            true
        }
        _ => false,
    }
}

/// Backspace on a conversation: put it away. No question first — nothing is
/// deleted, and the row going at once is the point. One open in another window
/// is explained rather than attempted, the same answer picking it up gives.
///
/// On a project it archives the project, or brings an archived one back.
/// Archiving asks first, because it puts away every conversation in the
/// project at once and ends whatever is running them; bringing one back only
/// moves it, so it does not ask. The folder itself is left alone.
pub fn archive(m: &mut Model, fx: &mut Vec<Effect>) {
    if let Some(project) = selected(m, NodeKind::Project) {
        return archive_project(m, fx, project);
    }
    let Some(session) = selected(m, NodeKind::Session) else {
        return;
    };
    if m.selected_session_status() == Some(ELSEWHERE) {
        m.overlays.push(Box::new(Confirm::ask(
            "open elsewhere",
            "That conversation looks open in another window. Archive it anyway?",
            Effect::Send(Request::ArchiveAnyway { session }),
        )));
        return;
    }
    fx.push(Effect::Send(Request::Archive { session }));
}

fn archive_project(m: &mut Model, fx: &mut Vec<Effect>, project: EntityId) {
    let Some(row) = m.world.project(project) else {
        return;
    };
    // Every copy of a linked project, from the one confirmation (M3.27).
    let each = |on: bool| {
        let copies = m.world.copies(project);
        super::send_all(
            copies
                .into_iter()
                .map(|project| Request::SetArchived { project, on })
                .collect(),
        )
    };
    if row.archived {
        fx.push(each(false));
        return;
    }
    let what = format!(
        "Archive {}? Every conversation in it is put away and anything running in it is          ended; one open in another window is left alone. Starting a new session in it, or          Backspace on it in the archive, brings it back.",
        row.name
    );
    let yes = each(true);
    m.overlays
        .push(Box::new(Confirm::ask("archive project", what, yes)));
}

/// `w`: mark the selected conversation as waiting, or clear the mark. Anything
/// but a live conversation is left alone: a saved one has nothing running to
/// wait on, and a project is not a conversation.
pub fn toggle_waiting(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(session) = selected(m, NodeKind::Session) else {
        return;
    };
    // A saved conversation can be marked (that is what a marked one is after
    // a restart); one open in another window is not ours to say anything about.
    if m.selected_session_status() == Some(ELSEWHERE) {
        return;
    }
    let on = !m.world.is_waiting(session);
    fx.push(Effect::Send(Request::SetWaiting { session, on }));
}

/// `s`: mute the selected session, or on any other row the project the cursor
/// is in, or unmute it. A muted one makes no sound when it finishes or asks
/// for something; everything it shows stays as it was. No question: the same
/// key undoes it.
pub fn toggle_muted(m: &mut Model, fx: &mut Vec<Effect>) {
    let target = selected(m, NodeKind::Session).or_else(|| super::projects::project_of(m));
    let Some(target) = target else {
        return;
    };
    let on = !m.world.is_muted(target);
    // A project's mute is every copy's (M3.27); a session is only itself.
    let targets = if m.world.project(target).is_some() {
        m.world.copies(target)
    } else {
        vec![target]
    };
    fx.push(super::send_all(
        targets
            .into_iter()
            .map(|target| Request::SetMuted { target, on })
            .collect(),
    ));
}

/// Choose the Claude account the project runs as. The accounts file decides
/// until somebody does, and a blank answer gives the decision back to it.
pub fn set_account(m: &mut Model) {
    let Some(project) = work_in(m) else {
        return say(m, "account", "There is no project here yet.");
    };
    let Some(row) = m.world.project(project) else {
        return say(m, "account", "That project is no longer there.");
    };
    let title = format!("account for {}", row.name);
    let form = Form::new(
        title,
        vec![Field::new(
            "account id from the accounts file — blank to follow the file",
        )],
        move |values| {
            let account = values.first().map(|a| a.trim().to_string());
            Some(Effect::Send(Request::SetAccount {
                project,
                account: account.filter(|a| !a.is_empty()),
            }))
        },
    );
    m.overlays.push(Box::new(form));
}

/// Turn checkouts-per-task on or off for the project the cursor is in. Rare,
/// so it lives in the jump list with the other verbs about the project itself.
pub fn toggle_isolated(m: &mut Model) {
    let Some(project) = work_in(m) else {
        return say(m, "checkouts", "There is no project here yet.");
    };
    let Some(row) = m.world.project(project) else {
        return say(m, "checkouts", "That project is no longer there.");
    };
    let (on, what) = if row.isolated {
        (
            false,
            format!(
                "Stop offering {} a checkout of its own per task? Tasks already running keep \
                 theirs, and nothing on disk is touched.",
                row.name
            ),
        )
    } else {
        (
            true,
            format!(
                "Let a new task in {} be given a checkout of its own, on a branch you name? \
                 Without a branch a task still runs in the project's folder.",
                row.name
            ),
        )
    };
    m.overlays.push(Box::new(Confirm::ask(
        "checkouts",
        what,
        Effect::Send(Request::SetIsolated { project, on }),
    )));
}

/// `p`: say something to the selected session without taking its pane.
pub fn prompt(m: &mut Model) {
    let Some(session) = selected(m, NodeKind::Session) else {
        return say(m, "say something", "Select a session first.");
    };
    let label = m.tree.node(m.tree.selected()).label.clone();
    let form = Form::new(
        format!("say something to {label}"),
        vec![Field::new("prompt")],
        move |values| {
            let text = values
                .first()
                .map(|t| t.trim().to_string())
                .unwrap_or_default();
            // Nothing typed, nothing sent — an empty Enter should not wake an
            // agent up.
            (!text.is_empty()).then_some(Effect::Send(Request::Prompt { session, text }))
        },
    );
    m.overlays.push(Box::new(form));
}

/// A named action the harness offered, chosen from the jump list.
///
/// One is understood. An id from a harness whose other end we do not have is
/// dropped, which is the same answer as before there was any other end at all.
pub fn harness(m: &mut Model, id: &str) {
    match id {
        RECLAIM => reclaim(m),
        START_AGAIN => start_again(m),
        // An id from a harness whose other end we do not have.
        _ => {}
    }
}

/// Start a session again, in a session of its own.
///
/// Deliberately not worded as picking a conversation up: the daemon applies
/// this to a plain shell as readily as to an agent, and it is the one that
/// knows which this is. The daemon also refuses while the old session is still
/// running, which is the only case worth guarding and is guarded where the
/// truth is.
fn start_again(m: &mut Model) {
    let Some(session) = selected(m, NodeKind::Session) else {
        return say(m, "start again", "Select a session first.");
    };
    let label = m.tree.node(m.tree.selected()).label.clone();
    let confirm = Confirm::ask(
        "start again",
        format!("Start {label} again, in a session of its own?"),
        Effect::Send(Request::StartAgain { session }),
    );
    m.overlays.push(Box::new(confirm));
}

/// Put a worktree away. Asks first, and refuses outright for a checkout we did
/// not make — that asymmetry is the whole reason the row records who cut it.
fn reclaim(m: &mut Model) {
    let Some(session) = selected(m, NodeKind::Session) else {
        return say(
            m,
            "put away",
            "Select a task that has a checkout of its own and try again.",
        );
    };
    let Some(row) = m.world.checkout_of(session) else {
        return say(
            m,
            "put away",
            "That task works in the project's own folder, so there is no checkout to put away.",
        );
    };
    let worktree = row.id;
    if !row.ours {
        return say(
            m,
            "put away",
            format!(
                "{} was not made here, so it is not ours to remove.",
                row.name
            ),
        );
    }
    // Says what actually happens, including the part the person cannot get
    // back: the removal is forced, so anything uncommitted in that checkout
    // goes with it.
    let question = format!(
        "Put {} away? Anything running in it ends, and the checkout is removed          along with any uncommitted work in it. The branch itself stays.",
        row.name
    );
    let confirm = Confirm::ask(
        "put away",
        question,
        Effect::Send(Request::Reclaim { worktree }),
    );
    m.overlays.push(Box::new(confirm));
}

/// Something worth reading, when the answer is "not from here".
fn say(m: &mut Model, title: &str, what: impl Into<String>) {
    m.overlays.push(Box::new(Confirm::say(title, what)));
}

/// Where a new task would go: the selected project or worktree, or the one the
/// selected session lives in.
fn work_in(m: &Model) -> Option<EntityId> {
    if m.tree.is_empty() {
        return None;
    }
    let mut at: Option<NodeId> = Some(m.tree.selected());
    while let Some(id) = at {
        let node = m.tree.node(id);
        // The archive folder is not somewhere work happens.
        if node.kind == NodeKind::Folder {
            return None;
        }
        if node.kind != NodeKind::Session {
            return Some(EntityId(node.key));
        }
        at = node.parent;
    }
    None
}

/// The selected row, if it is what was asked for.
fn selected(m: &Model, kind: NodeKind) -> Option<EntityId> {
    if m.tree.is_empty() {
        return None;
    }
    let node = m.tree.node(m.tree.selected());
    (node.kind == kind).then_some(EntityId(node.key))
}
