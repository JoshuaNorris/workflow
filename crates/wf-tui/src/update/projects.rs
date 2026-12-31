//! Pointing the app at a folder, taking one off the list, and stopping the
//! background process.
//!
//! The three things that are about the app's own furniture rather than about an
//! agent. Two of them are worded with more care than anything else in the
//! crate, because the app now has two verbs that sound identical and are not:
//! **forgetting** a project takes a row away and leaves every byte on disk, and
//! **putting away** a worktree deletes a checkout. Whichever one a person is
//! about to do, the panel in front of them says which.
//!
//! Forgetting has one exception, and it is why there are two forget dialogs
//! here rather than one: a project this app cut checkouts under can be asked to
//! put them away on its way off the list, because that row is the only place
//! the app's claim on them lives and it is about to go. The exception is
//! opt-in, it is never the default, and the dialog that offers it drops the
//! promise the other one makes.

use wf_core::proto::{EntityId, Request};

use crate::hosts::ids::{host_of, HostNo, LOCAL};
use crate::model::tree::{NodeId, NodeKind};
use crate::model::world::HostState;
use crate::model::{Model, ShelfAsk};
use crate::msg::Effect;
use crate::overlay::{Confirm, Field, Form, ShelfItem};

/// `a`: point the app at a folder.
pub fn add(m: &mut Model) {
    // With other machines in the list, a folder on one of them is typed after
    // its name — `merger-box:/home/josh/thing` — and is that machine's path to
    // resolve: this one must never make it absolute against its own folder.
    let hosts = m.world.host_names();
    let label = match hosts.first() {
        None => "folder — a path on this machine".to_string(),
        Some(first) => format!("folder — a path on this machine, or {first}:/path there"),
    };
    // A second, optional field makes the folder one of its agents' projects
    // — `hanz` for what `claude --agent hanz` starts there. Which agents the
    // folder has is the daemon's to check, because the folder may be on
    // another machine; one it does not have comes back naming the ones it does.
    let fields = vec![
        Field::new(label),
        Field::new("agent — optional, one the folder defines (hanz)"),
    ];
    let form = Form::new("add a project", fields, move |values| {
        let typed = values.first().map(|p| unquote(p)).unwrap_or_default();
        let path = if crate::hosts::split_path(&hosts, &typed).is_some() {
            typed
        } else {
            here(&typed, std::env::current_dir().ok())
        };
        let agent = values
            .get(1)
            .map(|a| a.trim().to_string())
            .unwrap_or_default();
        // Nothing typed, nothing sent.
        (!path.is_empty()).then_some(Effect::Send(Request::AddProject { path, agent }))
    });
    m.overlays.push(Box::new(form));
}

/// Take the project this row is in off the list.
pub fn forget(m: &mut Model) {
    let Some(project) = project_of(m) else {
        return say(m, "forget", "There is no project to forget yet.");
    };
    // The project's own name, not its row's label, which carries its account.
    let Some(name) = m.world.project(project).map(|p| p.name.clone()) else {
        return say(m, "forget", "That project is no longer there.");
    };
    let confirm = match m.world.ours_under(project) {
        0 => keep_the_disk(project, &name),
        ours => spend_the_claim(project, &name, ours),
    };
    m.overlays.push(Box::new(confirm));
}

/// The dialog for a project with no checkouts of ours under it, which is most
/// of them.
///
/// Says the part people are actually afraid of, first and plainly. The
/// neighbouring action in this same list removes a checkout from disk, so
/// "nothing is deleted" is the sentence that tells them apart — and it is
/// still literally true here, because there is nothing this app could remove
/// even if it were asked to.
fn keep_the_disk(project: EntityId, name: &str) -> Confirm {
    Confirm::ask(
        "forget",
        format!(
            "Forget {name}? It goes off the list, and anything running in it ends. \
             Nothing on disk is touched — not the repository, not a checkout, not a branch. \
             Add it again whenever you like: the checkouts come back as rows, but no longer \
             as ones this app may remove."
        ),
        Effect::Send(Request::Forget {
            project,
            put_away: false,
        }),
    )
}

/// The dialog for a project this app cut checkouts under.
///
/// The claim on those checkouts lives on the project's rows and dies with
/// them: nothing may remember a cut checkout past the project that held it,
/// because a memory like that can only be matched back up by path, and paths
/// get reused — which is how the app would come to believe it cut something it
/// never cut, and offer to delete it. So forgetting is the last moment the
/// claim can be spent, and the box is the person spending it.
///
/// The wording has to change with it. The other dialog promises nothing on
/// disk is touched, and that promise would be a lie the moment somebody ticked
/// the box, so this one says what the box does and what leaving it alone does,
/// and both halves are true.
fn spend_the_claim(project: EntityId, name: &str, ours: usize) -> Confirm {
    // "Afterwards" was wrong, and wrong in the direction that matters: nothing
    // comes back after forgetting at all. It comes back if the project is added
    // again, which is the condition the other dialog states and which this one
    // dropped on its way to being one sentence shorter.
    let (count, were, them, comes_back) = if ours == 1 {
        (
            "1 checkout".to_string(),
            "was",
            "it",
            "the checkout comes back as a row",
        )
    } else {
        (
            format!("{ours} checkouts"),
            "were",
            "them",
            "the checkouts come back as rows",
        )
    };
    Confirm::ask(
        "forget",
        format!(
            "Forget {name}? It goes off the list, and anything running in it ends. \
             {count} here {were} cut by this app, and this is the last moment it can put \
             {them} away: add the project again and {comes_back} this app may not remove. \
             Leave the box alone and nothing on disk is touched."
        ),
        Effect::Send(Request::Forget {
            project,
            put_away: false,
        }),
    )
    .offering(
        format!("remove {them} from disk first"),
        Effect::Send(Request::Forget {
            project,
            put_away: true,
        }),
    )
}

/// `u`: ask which conversations the project the cursor is in has had put away.
///
/// The list is the daemons' to give — it is on each machine's disk, where the
/// archive tool in a terminal adds to it too — so this only asks, and
/// remembers what it asked. A project with copies on other machines asks every
/// copy whose machine is there to answer, and names the ones that are not, so
/// a box that is down never looks like a box with nothing put away. [`offer`]
/// is what the answers do.
pub fn unarchive(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(project) = project_of(m) else {
        return say(m, "bring back", "There is no project here yet.");
    };
    let mut ask = ShelfAsk {
        project,
        waiting: Vec::new(),
        found: Vec::new(),
        missed: Vec::new(),
    };
    for copy in m.world.copies(project) {
        match host_of(copy.0) {
            LOCAL => ask.waiting.push(copy),
            host => match m.world.host(host) {
                Some(line) if line.state() == HostState::Connected => ask.waiting.push(copy),
                Some(line) => ask.missed.push(line.name.clone()),
                None => {}
            },
        }
    }
    if ask.waiting.is_empty() {
        m.asked_shelf = Some(ask);
        return finish(m);
    }
    for copy in &ask.waiting {
        fx.push(Effect::Send(Request::ListArchived { project: *copy }));
    }
    m.asked_shelf = Some(ask);
}

/// What one copy's daemon found put away. The list opens once every copy
/// asked has answered.
pub fn offer(m: &mut Model, copy: EntityId, found: Vec<wf_core::proto::Archived>) {
    let Some(ask) = m.asked_shelf.as_mut() else {
        return;
    };
    let Some(at) = ask.waiting.iter().position(|c| *c == copy) else {
        return;
    };
    ask.waiting.remove(at);
    ask.found.extend(found.into_iter().map(|a| (copy, a)));
    if ask.waiting.is_empty() {
        finish(m);
    }
}

/// A machine went away, or its daemon could not answer, while its copy's list
/// was still owed: it is named as missed rather than waited on for ever.
pub fn shelf_lost(m: &mut Model, host: HostNo) {
    let Some(ask) = m.asked_shelf.as_mut() else {
        return;
    };
    let before = ask.waiting.len();
    ask.waiting.retain(|c| host_of(c.0) != host);
    if ask.waiting.len() == before {
        return;
    }
    let name = match host {
        LOCAL => "this machine".to_string(),
        host => m
            .world
            .host(host)
            .map_or_else(|| "a machine".to_string(), |l| l.name.clone()),
    };
    ask.missed.push(name);
    if ask.waiting.is_empty() {
        finish(m);
    }
}

/// Every answer in: a list to choose from, newest first, or a plain
/// "nothing" — either way saying which machines could not be asked.
///
/// Only while nothing else is on screen: a list popping up over whatever the
/// person has since started doing would be taken for something they did.
fn finish(m: &mut Model) {
    let Some(ask) = m.asked_shelf.take() else {
        return;
    };
    if !m.overlays.is_empty() {
        return;
    }
    let missed = match ask.missed.as_slice() {
        [] => None,
        names => Some(format!("Could not reach {}.", names.join(", "))),
    };
    if ask.found.is_empty() {
        let name = m.world.project(ask.project).map(|p| p.name.clone());
        let mut what = match name {
            Some(name) => format!("Nothing has been put away for {name}."),
            None => "Nothing has been put away for that project.".to_string(),
        };
        if let Some(missed) = missed {
            what = format!("{what} {missed}");
        }
        return say(m, "bring back", what);
    }
    let several = m.world.copies(ask.project).len() > 1;
    let mut items: Vec<ShelfItem> = ask
        .found
        .into_iter()
        .map(|(copy, archived)| ShelfItem {
            machine: several
                .then(|| m.world.machine_of(copy).map(str::to_string))
                .flatten(),
            copy,
            archived,
        })
        .collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.archived.updated));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    m.overlays
        .push(Box::new(crate::overlay::Shelf::new(items, missed, now)));
}

/// `t`: put the project the cursor is in away for later, or bring it back.
/// No question, like `w`: nothing about the project changes but where it is
/// listed, and the same key undoes it.
pub fn toggle_later(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(project) = project_of(m) else {
        return;
    };
    let Some(row) = m.world.project(project) else {
        return;
    };
    let on = !row.later;
    // Every copy of a linked project (M3.27).
    let copies = m.world.copies(project);
    fx.push(super::send_all(
        copies
            .into_iter()
            .map(|project| Request::SetLater { project, on })
            .collect(),
    ));
}

/// `1`: mark the project the cursor is in as top priority, or take the mark
/// off. No question, like `t`: the same key undoes it.
pub fn toggle_priority(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(project) = project_of(m) else {
        return;
    };
    let Some(row) = m.world.project(project) else {
        return;
    };
    let on = !row.priority;
    let copies = m.world.copies(project);
    fx.push(super::send_all(
        copies
            .into_iter()
            .map(|project| Request::SetPriority { project, on })
            .collect(),
    ));
}

/// `e`: say you are working on the project the cursor is in from another app,
/// or that you have stopped. No question: the same key undoes it.
pub fn toggle_elsewhere(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(project) = project_of(m) else {
        return;
    };
    let Some(row) = m.world.project(project) else {
        return;
    };
    let on = row.elsewhere == 0;
    fx.push(Effect::Send(Request::SetElsewhere { project, on }));
}

/// `m`: pick the project the cursor is in up, to move it among the others.
///
/// The cursor goes to the project itself, so the row being carried is the one
/// that is highlighted whichever of its conversations was under it.
pub fn pick_up(m: &mut Model) {
    let Some(node) = project_node(m) else {
        return say(m, "move", "There is no project to move yet.");
    };
    let order = m.world.project_order();
    let listed = order
        .iter()
        .filter(|id| m.world.copies(**id)[0] == **id)
        .count();
    if listed < 2 {
        return say(
            m,
            "move",
            "There is only one project, so there is no other order to put it in.",
        );
    }
    // The listing the cursor is in, of a project that has two.
    m.tree.reveal(node);
    m.reordering = Some(order);
}

/// An arrow while a project is held: one place up or down the list. At either
/// end it does nothing and says nothing; the project is already as far as it
/// goes.
pub fn shift(m: &mut Model, down: bool) {
    let Some(node) = project_node(m).map(|id| m.tree.node(id)) else {
        return;
    };
    let (project, below) = (EntityId(node.key), node.below);
    if m.world
        .shift_project(project, below, down, m.harness, m.link.is_down())
    {
        m.rebuild_tree();
    }
}

/// Enter: put it down here. The whole order goes to the daemon in one request,
/// and only if it is not the one the list started in.
pub fn place(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(before) = m.reordering.take() else {
        return;
    };
    let order = m.world.project_order();
    if order != before {
        fx.push(Effect::Send(Request::OrderProjects { order }));
    }
}

/// Esc: the list goes back to how it was when the project was picked up.
pub fn put_back(m: &mut Model) {
    let Some(before) = m.reordering.take() else {
        return;
    };
    m.world.set_project_order(&before);
    m.rebuild_tree();
}

/// Stop the background process, and go with it.
///
/// Leaving as well is not politeness: the app starts a daemon whenever nothing
/// answers, so an app that stayed would start another one within the second and
/// the command would do nothing at all.
pub fn stop_daemon(m: &mut Model) {
    let confirm = Confirm::ask(
        "stop everything",
        "Stop the background process and leave? Every session it holds ends, \
         agents included. Closing this window on its own leaves them running."
            .to_string(),
        Effect::StopDaemon,
    );
    m.overlays.push(Box::new(confirm));
}

/// Something worth reading, when the answer is "not from here".
fn say(m: &mut Model, title: &str, what: impl Into<String>) {
    m.overlays.push(Box::new(Confirm::say(title, what)));
}

/// The project the cursor is in: the row itself, or whatever it hangs under.
/// A session three levels down still answers "this one", which is the reading
/// that needs no explanation.
pub(super) fn project_of(m: &Model) -> Option<EntityId> {
    project_node(m).map(|id| EntityId(m.tree.node(id).key))
}

/// The same, as the row: a project can have two.
fn project_node(m: &Model) -> Option<NodeId> {
    if m.tree.is_empty() {
        return None;
    }
    let mut at: Option<NodeId> = Some(m.tree.selected());
    while let Some(id) = at {
        let node = m.tree.node(id);
        if node.kind == NodeKind::Project {
            return Some(id);
        }
        at = node.parent;
    }
    // A row with no project above it is not a shape the daemon sends. Declining
    // beats guessing: the panel says there is nothing to forget.
    None
}

/// A relative path, made absolute **here** — where the person typing it is.
///
/// The daemon is the one that resolves paths, and its working directory is
/// wherever the app that started it was launched from, which may be a different
/// session, a different day and a different folder. `..\sibling` typed into this
/// form means the sibling of *this* window's folder, so it is settled on this
/// side while the answer is still knowable.
fn here(typed: &str, cwd: Option<std::path::PathBuf>) -> String {
    let path = std::path::Path::new(typed);
    if typed.is_empty() || path.is_absolute() {
        return typed.to_string();
    }
    match cwd {
        Some(cwd) => cwd.join(path).display().to_string(),
        None => typed.to_string(),
    }
}

/// A path as it arrives from a file manager: quoted, and sometimes with a
/// stray newline from the clipboard. Both are the person's path, not a
/// different one.
fn unquote(text: &str) -> String {
    let text = text.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(text);
    text.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_path_is_settled_where_the_person_typing_it_is() {
        // The daemon would otherwise resolve it against its own directory,
        // which is wherever the app that started it was launched from — another
        // session, another day, another folder.
        let base = std::path::PathBuf::from("C:/code/app");
        assert_eq!(
            here("../other", Some(base.clone())),
            base.join("../other").display().to_string()
        );
        // An absolute one is left exactly as typed.
        let full = if cfg!(windows) {
            "D:/srv/thing"
        } else {
            "/srv/thing"
        };
        assert_eq!(here(full, Some(base.clone())), full);
        assert_eq!(here("", Some(base.clone())), "");
        // A Windows path with a root and no drive is not absolute, and joining
        // it onto the current directory is what gives it that drive and nothing
        // else — which is exactly what `\srv\thing` means when someone types it.
        if cfg!(windows) {
            assert_eq!(here("/srv/thing", Some(base)), "C:/srv/thing");
        }
    }

    #[test]
    fn a_path_pasted_from_a_file_manager_arrives_unquoted() {
        assert_eq!(unquote("  \"C:\\code\\app\"  "), "C:\\code\\app");
        assert_eq!(unquote("/home/josh/app"), "/home/josh/app");
        assert_eq!(unquote(""), "");
        // A lone quote is part of the name, however unlikely: stripping one end
        // of a pair that is not a pair changes the path.
        assert_eq!(unquote("\"half"), "\"half");
    }
}
