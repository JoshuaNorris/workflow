//! Pointing the app at a folder, taking one off the list, and stopping the
//! background process.
//!
//! The three things that are about the app's own furniture rather than about an
//! agent. Two of them are worded with more care than anything else in the
//! crate, because the app now has two verbs that sound identical and are not:
//! **forgetting** a project takes a row away and leaves every byte on disk, and
//! **putting away** a worktree deletes a checkout. Whichever one a person is
//! about to do, the panel in front of them says which.

use wf_core::proto::{EntityId, Request};

use crate::model::tree::{NodeId, NodeKind};
use crate::model::Model;
use crate::msg::Effect;
use crate::overlay::{Confirm, Field, Form};

/// `a`: point the app at a folder.
pub fn add(m: &mut Model) {
    let form = Form::new(
        "add a project",
        vec![Field::new("folder — a path on this machine")],
        |values| {
            let typed = values.first().map(|p| unquote(p)).unwrap_or_default();
            let path = here(&typed, std::env::current_dir().ok());
            // Nothing typed, nothing sent.
            (!path.is_empty()).then_some(Effect::Send(Request::AddProject { path }))
        },
    );
    m.overlays.push(Box::new(form));
}

/// Take the project this row is in off the list.
pub fn forget(m: &mut Model) {
    let Some(project) = project_of(m) else {
        return say(m, "forget", "There is no project to forget yet.");
    };
    let Some(name) = m
        .tree
        .find(project.0)
        .map(|id| m.tree.node(id).label.clone())
    else {
        return say(m, "forget", "That project is no longer there.");
    };
    // Says the part people are actually afraid of, first and plainly. The
    // neighbouring action in this same list removes a checkout from disk, so
    // "nothing is deleted" is the sentence that tells them apart.
    //
    // And then the part that is not free, which the first draft of this panel
    // hid behind "add it again whenever you like": forgetting takes the rows
    // with it, and a row is where *we cut this one* is written down. Re-adding
    // the project finds the same checkouts and cannot tell whose they are, so
    // it marks them all as not ours — and the app can no longer put them away.
    let question = format!(
        "Forget {name}? It goes off the list, and anything running in it ends. \
         Nothing on disk is touched — not the repository, not a checkout, not a branch. \
         Add it again whenever you like: the checkouts come back as rows, but no longer \
         as ones this app may remove."
    );
    let confirm = Confirm::ask(
        "forget",
        question,
        Effect::Send(Request::Forget { project }),
    );
    m.overlays.push(Box::new(confirm));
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
fn project_of(m: &Model) -> Option<EntityId> {
    if m.tree.is_empty() {
        return None;
    }
    let mut at: Option<NodeId> = Some(m.tree.selected());
    while let Some(id) = at {
        let node = m.tree.node(id);
        if node.kind == NodeKind::Project {
            return Some(EntityId(node.key));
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
