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

use crate::harness::{RECLAIM, START_AGAIN};
use crate::model::tree::{NodeId, NodeKind};
use crate::model::Model;
use crate::msg::Effect;
use crate::overlay::{Confirm, Field, Form};

/// `n`: cut a branch, start an agent, ask it for something.
pub fn new_task(m: &mut Model) {
    let Some(parent) = work_in(m) else {
        return say(m, "new task", "There is nowhere to start one yet.");
    };
    let form = Form::new(
        "new task",
        vec![
            Field::new("branch — leave blank to work in the project itself"),
            Field::new("what should it do?"),
        ],
        move |values| {
            let branch = values
                .first()
                .map(|b| b.trim().to_string())
                .unwrap_or_default();
            let prompt = values
                .get(1)
                .map(|p| p.trim().to_string())
                .unwrap_or_default();
            Some(Effect::Send(Request::Start {
                parent,
                branch: (!branch.is_empty()).then_some(branch),
                prompt,
            }))
        },
    );
    m.overlays.push(Box::new(form));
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
    let Some(worktree) = selected(m, NodeKind::Worktree) else {
        return say(
            m,
            "put away",
            "Select a worktree — a task's own checkout — and try again.",
        );
    };
    let Some(row) = m.world.worktree(worktree) else {
        return say(m, "put away", "That worktree is no longer there.");
    };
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
