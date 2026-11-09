//! Moving a project's folder, and everything kept by its path with it.
//!
//! A project's path is written down in more places than its row. Git writes it
//! into every checkout linked to the repository, and into the repository for
//! every checkout; the CLI names the directory it keeps the folder's
//! conversations and memory in after it, once per account. Moving the folder
//! in Explorer breaks all of them at once, and none of them says so: the
//! project shows no history, a checkout says it is not a repository, and the
//! row points at a folder that is not there.
//!
//! So a move is one verb that does all of it, in an order chosen so that every
//! step after the first can be undone by the steps before it:
//!
//! 1. **Look, and refuse, before touching anything.** Something running in the
//!    folder, a destination already there, a folder inside a bigger
//!    repository, a conversation directory whose new name is taken, the app's
//!    own running copy inside it — each is said in words and nothing moves.
//! 2. **The folder.** One rename, which either happens or does not. Something
//!    outside the app with a file open in it is the usual reason it does not,
//!    and Windows says so here, before anything else has changed.
//! 3. **Git's links**, mended by `git worktree repair` from the new place.
//! 4. **The conversations**, renamed account by account.
//! 5. **The rows**, last, because they are the one part a failure cannot
//!    leave half done.
//!
//! A failure at 3 or 4 puts the folder back and mends git's links again from
//! where it started, so the person is left with what they had.
//!
//! **What it does not carry.** The CLI's own record of which folders it has
//! been told to trust is kept by path in a file it owns, and this app writes
//! to that file only for checkouts it cut itself (L4's trust note). So the
//! first conversation started in a moved folder asks that question once.
//! Neither is the accounts file written: a project whose account came from a
//! folder named in it keeps that account by having it chosen, which is the
//! app's own record and survives the file saying something else.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use wf_agent::rehome::{self, Rename};
use wf_agent::{conversations, worktree};
use wf_core::proto::{Entity, EntityId};
use wf_core::status;

use crate::daemon::Daemon;
use crate::projects::{key, name_of, same_path};

impl Daemon {
    /// Move a project's folder to `to`, with its checkouts' links and its
    /// conversations. Nothing is left half moved: refused before anything is
    /// touched, or put back if a later part fails.
    pub fn move_project(self: &Arc<Self>, project: EntityId, to: &Path) -> io::Result<()> {
        let row = self
            .project_row_of(project)
            .ok_or_else(|| io::Error::other("that project is no longer in the list"))?;
        let from = PathBuf::from(&row.path);
        let to = destination(&from, to)?;
        // **One folder, one row to move it from.** A folder that is also an
        // agent's project, or several, would leave the others at a path that
        // is no longer there — and moving them all from one row is moving
        // projects the person did not pick.
        let sharing: Vec<String> = self
            .projects()
            .into_iter()
            .filter(|p| p.id != project && same_path(&p.path, &from))
            .map(|p| p.name)
            .collect();
        if !sharing.is_empty() {
            return Err(io::Error::other(format!(
                "{} is also {} in the list; forget those first, then move it",
                from.display(),
                sharing.join(", ")
            )));
        }
        self.nothing_running_in(project)?;
        let linked = linked_checkouts(&from)?;

        // Held from here to the rows: the sweep would otherwise list the
        // checkouts half way through, find them gone, and drop their rows.
        let settling = self.checkout_lock();
        let renames = self.conversation_renames(&from, &to)?;
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(&from, &to).map_err(|e| could_not_move(&from, &e))?;

        let mended = match &linked {
            Links::Main(checkouts) => {
                let now: Vec<PathBuf> = checkouts.iter().map(|c| carried(c, &from, &to)).collect();
                worktree::repair(&to, &now)
            }
            Links::Linked => worktree::repair(&to, &[]),
            Links::None => Ok(()),
        };
        let done = mended.and_then(|()| rehome::apply(&renames));
        if let Err(e) = done {
            put_back(&from, &to, &linked);
            return Err(io::Error::other(format!(
                "{} was not moved, and is where it was: {e}",
                row.name
            )));
        }

        let checkouts: Vec<(EntityId, String)> = self
            .worktrees_of(project)
            .into_iter()
            .filter_map(|w| {
                let now = carried(Path::new(&w.path), &from, &to);
                (!same_path(&w.path, &now)).then(|| (w.id, now.display().to_string()))
            })
            .collect();
        let path = to.display().to_string();
        // An agent's project is called after the agent, wherever it lives.
        let name = if row.agent.is_empty() {
            name_of(&to)
        } else {
            row.name.clone()
        };
        self.rehome(project, &path, &name, &checkouts);
        self.keep_account(project, &row.account, &path);
        drop(settling);

        // Rows of sessions that have finished: their recipe would start them
        // again in a folder that is not there. What they said is on disk and
        // comes back as a saved conversation on the scan below.
        let finished = self.finished_under(project);
        self.end_sessions(&finished);
        self.reconcile(project);
        self.scan_conversations_of(project);
        Ok(())
    }

    /// Refuse while anything has a working directory in the project: a session
    /// of ours still running, or a conversation open in another window.
    fn nothing_running_in(&self, project: EntityId) -> io::Result<()> {
        let mut busy = Vec::new();
        for (id, name, state) in self.sessions_under(project) {
            let running = self.session(id).is_some_and(|s| s.exit().is_none());
            if running || state == status::ELSEWHERE {
                busy.push(name);
            }
        }
        if busy.is_empty() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "something is still running in it ({}). End it first, then move the project",
            busy.join(", ")
        )))
    }

    /// Every session row under a project or one of its checkouts.
    fn sessions_under(&self, project: EntityId) -> Vec<(EntityId, String, String)> {
        let checkouts: Vec<EntityId> = self.worktrees_of(project).iter().map(|w| w.id).collect();
        self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Session(s) if s.parent == project || checkouts.contains(&s.parent) => {
                        Some((s.id, s.name.clone(), s.status.clone()))
                    }
                    _ => None,
                })
                .collect()
        })
    }

    /// Sessions this daemon started under the project that have since ended.
    fn finished_under(&self, project: EntityId) -> Vec<EntityId> {
        self.sessions_under(project)
            .into_iter()
            .map(|(id, _, _)| id)
            .filter(|&id| !self.is_past(id))
            .collect()
    }

    /// Every rename the move needs, in every config directory conversations are
    /// kept in. Refused if any one of them cannot be done.
    fn conversation_renames(&self, from: &Path, to: &Path) -> io::Result<Vec<Rename>> {
        let mut renames = Vec::new();
        for config in self.config_dirs() {
            renames.extend(rehome::plan(&config, from, to)?);
        }
        Ok(renames)
    }

    /// Where conversations are kept: the one a test named, else every
    /// account's, else the CLI's own. None at all for a daemon that was not
    /// told to look at the disk.
    fn config_dirs(&self) -> Vec<PathBuf> {
        if let Some(root) = self.config_root.lock().expect("config root lock").clone() {
            return vec![root];
        }
        if !self.watching.load(Ordering::SeqCst) {
            return Vec::new();
        }
        let mut dirs: Vec<PathBuf> = self
            .registry()
            .map(|r| r.accounts().iter().map(|a| a.config_dir.clone()).collect())
            .unwrap_or_default();
        dirs.extend(conversations::config_dir());
        dirs.sort_by_key(|d| key(d));
        dirs.dedup_by_key(|d| key(d));
        dirs
    }

    /// A project whose account came from the accounts file naming its old
    /// folder keeps it, by having it chosen. The file may say something else
    /// about the new folder, or nothing.
    fn keep_account(&self, project: EntityId, account: &str, path: &str) {
        let Some(registry) = self.registry() else {
            return;
        };
        let pinned = self.project_row_of(project).is_some_and(|p| p.pinned);
        if !pinned && !account.is_empty() && registry.resolve(path) != account {
            self.set_account(project, account, true);
        }
    }
}

/// How a project's folder is linked to other checkouts by git.
enum Links {
    /// The repository itself, with these checkouts linked to it.
    Main(Vec<PathBuf>),
    /// A checkout linked to a repository somewhere else.
    Linked,
    /// Not a repository, or one with nothing linked either way.
    None,
}

/// Which of the three this folder is. A folder inside a bigger repository is
/// refused: moving it out would take part of somebody's repository away from
/// the rest of it.
fn linked_checkouts(folder: &Path) -> io::Result<Links> {
    if !worktree::is_repo(folder) {
        return Ok(Links::None);
    }
    let root = worktree::root(folder)?;
    if !same_path(&root.display().to_string(), folder) {
        return Err(io::Error::other(format!(
            "it is a folder inside the repository at {}; move that instead",
            root.display()
        )));
    }
    if folder.join(".git").is_file() {
        return Ok(Links::Linked);
    }
    let others: Vec<PathBuf> = worktree::list(folder)?
        .into_iter()
        .map(|c| c.path)
        .filter(|p| !same_path(&folder.display().to_string(), p))
        .collect();
    Ok(if others.is_empty() {
        Links::None
    } else {
        Links::Main(others)
    })
}

/// Where the folder is going, checked: somewhere that is not there yet, and not
/// inside the folder itself. The app's own running copy is refused too — a
/// program cannot move the folder it is running from.
fn destination(from: &Path, to: &Path) -> io::Result<PathBuf> {
    if !to.is_absolute() {
        return Err(io::Error::other(format!(
            "{} is not a full path; say where from the drive down",
            to.display()
        )));
    }
    if to.exists() {
        return Err(io::Error::other(format!(
            "{} is already there; choose a folder that is not",
            to.display()
        )));
    }
    if within(to, from) {
        return Err(io::Error::other("a folder cannot be moved inside itself"));
    }
    if std::env::current_exe().is_ok_and(|exe| within(&exe, from)) {
        return Err(io::Error::other(
            "the app is running from inside it; close the app to move this one",
        ));
    }
    Ok(to.to_path_buf())
}

/// Whether `path` is `root` or inside it.
fn within(path: &Path, root: &Path) -> bool {
    let (path, root) = (key(path), key(root));
    path == root || path.starts_with(&format!("{root}/"))
}

/// Where something that was at `path` is once `from` has become `to`.
/// Unchanged when it was not inside `from`.
fn carried(path: &Path, from: &Path, to: &Path) -> PathBuf {
    if !within(path, from) {
        return path.to_path_buf();
    }
    let rest = &key(path)[key(from).len()..];
    // The rest is taken from the path as written, not from its levelled key:
    // only the separators and the case differ, and both keep their lengths.
    let written = path.to_string_lossy().replace('\\', "/");
    let rest = &written[written.len() - rest.len()..];
    let rest = rest.trim_start_matches('/');
    if rest.is_empty() {
        to.to_path_buf()
    } else {
        to.join(rest)
    }
}

/// The folder back where it was, and git's links mended from there again.
fn put_back(from: &Path, to: &Path, linked: &Links) {
    if std::fs::rename(to, from).is_err() {
        return;
    }
    let _ = match linked {
        Links::Main(checkouts) => worktree::repair(from, checkouts),
        Links::Linked => worktree::repair(from, &[]),
        Links::None => Ok(()),
    };
}

/// Why the folder itself would not move, in words a person can act on.
fn could_not_move(from: &Path, e: &io::Error) -> io::Error {
    let why = match e.kind() {
        io::ErrorKind::PermissionDenied => {
            "something outside the app has a file or folder in it open — an editor, a \
             terminal, Studio Pro. Close it and try again"
                .to_string()
        }
        io::ErrorKind::CrossesDevices => {
            "the new place is on another drive, and a move there would be a copy".to_string()
        }
        _ => e.to_string(),
    };
    io::Error::new(e.kind(), format!("{} was not moved: {why}", from.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(text: &str) -> PathBuf {
        PathBuf::from(text)
    }

    #[test]
    fn a_checkout_inside_the_folder_goes_with_it_and_one_outside_stays() {
        let (from, to) = (p("/code/app"), p("/work/app"));
        assert_eq!(
            carried(&p("/code/app/.worktrees/wt-1"), &from, &to),
            p("/work/app/.worktrees/wt-1")
        );
        assert_eq!(carried(&p("/code/app-wt"), &from, &to), p("/code/app-wt"));
        assert_eq!(carried(&p("/code/app"), &from, &to), to);
    }

    #[test]
    fn inside_means_inside_and_not_a_longer_name_beside_it() {
        assert!(within(&p("/code/app/src"), &p("/code/app")));
        assert!(within(&p("/code/app"), &p("/code/app")));
        assert!(!within(&p("/code/app-old"), &p("/code/app")));
    }

    #[test]
    fn a_destination_that_is_there_already_is_refused() {
        let here = std::env::temp_dir();
        let e = destination(&p("/nowhere/app"), &here).expect_err("it exists");
        assert!(e.to_string().contains("already there"), "{e}");
    }

    #[test]
    fn a_folder_cannot_go_inside_itself() {
        let from = std::env::temp_dir().join("wf-moving-self");
        let e = destination(&from, &from.join("deeper")).expect_err("inside itself");
        assert!(e.to_string().contains("inside itself"), "{e}");
    }
}
