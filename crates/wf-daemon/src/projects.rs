//! The rows a person manages: projects, and the checkouts git says are under
//! them.
//!
//! Three verbs. **Adding** one is a person pointing at a folder. **Forgetting**
//! one takes the row away and touches nothing on disk — the opposite of putting
//! a worktree away, and the confirmation in the app says so, because a person
//! about to remove a project from a list should never have to wonder which of
//! the two they are doing. It will put the checkouts this app cut away first if
//! it is asked to, which is the one way anything here reaches the disk, and it
//! is asked in that same confirmation and never assumed. **Reconciling** is git
//! having the last word on which checkouts exist, which is the only way a
//! worktree made or removed outside this app is ever noticed — including a
//! branch renamed under one, which is how a row's name stays true.
//!
//! Paths are compared, not trusted. Git answers in forward slashes even on
//! Windows, we build paths with backslashes, and Windows does not care about
//! case — so three spellings of one directory reach this file and all three
//! have to mean the same row.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use wf_agent::worktree::{self, Cut};
use wf_core::proto::{Entity, EntityId, Project, Worktree as WorktreeRow};

use crate::daemon::Daemon;

impl Daemon {
    /// Register a folder, or hand back the project already on it.
    ///
    /// Idempotent on purpose: a daemon started twice in the same directory
    /// should find its project, not grow a second one. Whether that counts as
    /// news for the person who asked is decided where the asking is.
    pub fn add_project(&self, path: &Path) -> io::Result<EntityId> {
        self.add_project_as(path, "")
    }

    /// The same, as the project of one of the agents the folder defines — or
    /// an ordinary one, for an empty `agent`. Refused, naming the ones it does
    /// define, for an agent the folder does not: the CLI would otherwise start
    /// every session there as something that does not exist.
    pub fn add_project_as(&self, path: &Path, agent: &str) -> io::Result<EntityId> {
        let path = tidy(path)?;
        if !path.is_dir() {
            return Err(io::Error::other(format!(
                "{} is not a folder",
                path.display()
            )));
        }
        let agent = agent.trim();
        if !agent.is_empty() {
            let defined = wf_agent::agents::in_folder(&path);
            if !defined.iter().any(|d| d.name == agent) {
                let names: Vec<String> = defined.into_iter().map(|d| d.name).collect();
                return Err(io::Error::other(if names.is_empty() {
                    format!("{} defines no agents", path.display())
                } else {
                    format!(
                        "{} has no agent called {agent}; it has {}",
                        path.display(),
                        names.join(", ")
                    )
                }));
            }
        }
        if let Some(already) = self.project_as(&path, agent) {
            return Ok(already);
        }
        let name = match agent {
            "" => name_of(&path),
            agent => wf_agent::agents::title_of(agent),
        };
        let text = path.display().to_string();
        let id = self.insert(|id| {
            Entity::Project(Project {
                id,
                name,
                path: text,
                isolated: false,
                account: String::new(),
                pinned: false,
                later: false,
                archived: false,
                priority: false,
                muted: false,
                elsewhere: 0,
                agent: agent.to_string(),
                home: String::new(),
            })
        });
        self.follow_accounts_file(id);
        // A repository with checkouts already cut gets its rows now rather than
        // in up to two seconds' time.
        self.reconcile(id);
        self.scan_conversations_of(id);
        Ok(id)
    }

    /// The ordinary project on this folder, if there is one.
    pub fn project_at(&self, path: &Path) -> Option<EntityId> {
        self.project_as(path, "")
    }

    /// The project on this folder for `agent`, or the ordinary one for an
    /// empty `agent`. A folder can be several projects, one per agent.
    pub fn project_as(&self, path: &Path, agent: &str) -> Option<EntityId> {
        let path = tidy(path).unwrap_or_else(|_| path.to_path_buf());
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Project(p) if same_path(&p.path, &path) && p.agent == agent => Some(p.id),
                _ => None,
            })
        })
    }

    /// The agent a project talks to, or `None` for an ordinary one.
    pub(crate) fn agent_of(&self, project: EntityId) -> Option<String> {
        self.project_row(project)
            .map(|p| p.agent)
            .filter(|agent| !agent.is_empty())
    }

    /// Every project, as a row.
    pub fn projects(&self) -> Vec<Project> {
        self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Project(p) => Some(p.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    /// Take a project out of the list, with its checkouts' rows and whatever is
    /// running in it.
    ///
    /// **Nothing on disk is touched** — not the repository, not a worktree we
    /// cut, not a branch — unless `put_away` is set, which is the person
    /// having ticked a box in the confirmation. Reclaiming a worktree is still
    /// the verb that removes something; this only ever borrows it, and only
    /// because it was asked to.
    ///
    /// **Why the asking has to happen here.** The row is the one place "we cut
    /// this one" is written down, and it cannot outlive the project that holds
    /// it: a record matched back up by path would eventually meet a path
    /// something else had claimed, and offer to delete a checkout we never
    /// cut. So the ownership is spent at the moment of forgetting or not at
    /// all, and the person decides which.
    ///
    /// A checkout that will not go does not take the project down with it: the
    /// row goes either way — this is a confirmed forget — and what failed comes
    /// back as words, because the person asked for it and is entitled to know
    /// it did not all work.
    pub fn forget_project(self: &Arc<Self>, project: EntityId, put_away: bool) -> io::Result<()> {
        // Before the settling lock and before any row goes: `reclaim` takes
        // that same lock itself, and it needs the project's row to find the
        // repository to run git in.
        let mut trouble = Vec::new();
        if put_away {
            for checkout in self.worktrees_of(project).into_iter().filter(|w| w.ours) {
                if let Err(e) = self.reclaim(checkout.id) {
                    // Not every refusal leaves something behind. This list was
                    // taken before the lock, so a row the sweep dropped in the
                    // meantime answers "no such worktree" — and its directory
                    // is gone, which is the outcome that was asked for. The
                    // message below claims the checkout is still on disk, so
                    // the disk is what decides who goes in it.
                    if Path::new(&checkout.path).exists() {
                        trouble.push(format!("{}: {}", checkout.name, one_line(&e.to_string())));
                    }
                }
            }
        }
        let name = self
            .project_row(project)
            .map_or_else(|| "it".to_string(), |p| p.name);

        // Held for the same reason the reconcile holds it: a sweep already
        // inside `git worktree list` for this project would otherwise finish
        // and put its rows back, under a project that no longer exists.
        let _settling = self.checkout_lock();
        let worktrees: Vec<EntityId> = self.worktrees_of(project).iter().map(|w| w.id).collect();
        if self.with_world(|entities| {
            !entities
                .iter()
                .any(|e| matches!(e, Entity::Project(p) if p.id == project))
        }) {
            // Two clients confirming at once, and this is the slower one — but
            // it may still have spent seconds inside the retry ladder and have
            // a real warning to deliver. Saying only that the project has gone
            // would swallow it.
            return Err(io::Error::other(add_trouble(
                "that project is no longer in the list",
                &trouble,
            )));
        }
        let under: Vec<EntityId> = self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Session(s) if s.parent == project || worktrees.contains(&s.parent) => {
                        Some(s.id)
                    }
                    _ => None,
                })
                .collect()
        });
        self.end_sessions(&under);
        for worktree in worktrees {
            self.remove_entity(worktree);
        }
        self.remove_entity(project);
        if trouble.is_empty() {
            return Ok(());
        }
        Err(io::Error::other(add_trouble(
            &format!("{name} is off the list"),
            &trouble,
        )))
    }

    /// Every checkout row under a project.
    pub fn worktrees_of(&self, project: EntityId) -> Vec<WorktreeRow> {
        self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Worktree(w) if w.project == project => Some(w.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    /// Ask git what checkouts this project has, and make the rows agree.
    ///
    /// One cut by hand gets a row, marked as none of our business to remove —
    /// we cannot tell whose it is, and the safe answer to that is "not ours".
    /// One that has gone loses its row, and anything running in it ends, because
    /// its working directory does not exist any more.
    ///
    /// Not a repository, or git refusing to answer, changes nothing: a row is
    /// only ever taken away on a list we actually got.
    pub fn reconcile(&self, project: EntityId) {
        // Nothing may be cutting or removing a checkout while this runs, or the
        // rows and git would be read half way through one change.
        let _settling = self.checkout_lock();
        let Some(row) = self.project_row(project) else {
            return;
        };
        let path = PathBuf::from(&row.path);
        let Ok(root) = worktree::root(&path) else {
            return;
        };
        // Where its code lives online, which is how another machine's copy of
        // it is recognised (M3.27). Asked here because this is where git is
        // already being asked about it, and only when its repository moved.
        if let Some(home) = wf_agent::home::of(&root) {
            self.set_home(project, &home);
        }
        let Ok(found) = worktree::list(&root) else {
            return;
        };
        // The branch the project's own folder is on, for the record of working
        // time: a session there has no checkout row to read one off.
        if let Some(own) = found
            .iter()
            .find(|c| same_path(&row.path, &c.path))
            .filter(|c| c.named)
        {
            self.note_branch(project, &own.branch);
        }
        // Never the project itself, and never the repository it sits in: a
        // project registered on a subdirectory — `crates/wf-tui` of this one —
        // would otherwise adopt its own repository as a checkout under it.
        //
        // And never one that is not on disk. Git goes on listing a checkout
        // somebody deleted by hand until it is pruned, which can be days; the
        // directory being gone is the more honest answer, and it is the answer
        // a person deleting it expects the app to have.
        let root_text = root.display().to_string();
        let live: Vec<&Cut> = found
            .iter()
            .filter(|c| !same_path(&row.path, &c.path) && !same_path(&root_text, &c.path))
            .filter(|c| c.path.exists())
            .collect();
        for gone in self.worktrees_of(project) {
            if !live.iter().any(|c| same_path(&gone.path, &c.path)) {
                self.drop_worktree(gone.id);
            }
        }

        // **A name is read every time, not frozen at discovery.** A branch
        // renamed in another window leaves the row saying what the checkout
        // used to be called, for ever — git's answer here is the cheapest
        // truth there is about it, and we already have it in hand. Rows we
        // already have are all this pass touches; adopting new ones is below,
        // and is the repository's business alone.
        let known = self.worktrees_of(project);
        for cut in &live {
            if let Some(row) = known.iter().find(|w| same_path(&w.path, &cut.path)) {
                self.rename_worktree(row.id, &cut.branch, cut.named);
            }
        }

        // **Only the repository itself takes in strangers.** Git lists the main
        // checkout first, so that is how we know. A project registered *on* a
        // linked worktree would otherwise grow a row for the main checkout and
        // for every sibling worktree of the repository — the same directories
        // appearing under two projects, once as ours and once as not, which is
        // a tree that lies and a "put away" that is accepted from one row and
        // refused from the other. Rows we cut ourselves are kept either way:
        // they are in the list above, which is what decides removals.
        //
        // **Nor does an agent's project.** It is its folder seen through one
        // agent, beside the folder's ordinary project; the checkouts belong to
        // that one, and listing them again under every agent is the same
        // directories under several projects.
        if !row.agent.is_empty()
            || !found
                .first()
                .is_some_and(|main| same_path(&row.path, &main.path))
        {
            return;
        }
        for cut in live {
            if known.iter().any(|w| same_path(&w.path, &cut.path)) {
                continue;
            }
            let name = cut.branch.clone();
            let text = cut.path.display().to_string();
            self.insert_worktree(|id| {
                Entity::Worktree(WorktreeRow {
                    id,
                    project,
                    name,
                    path: text,
                    ours: false,
                })
            });
        }
    }

    /// A checkout's row and everything living in it, with nothing removed from
    /// disk — the checkout is already gone, which is why this is being called.
    fn drop_worktree(&self, worktree: EntityId) {
        let under: Vec<EntityId> = self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Session(s) if s.parent == worktree => Some(s.id),
                    _ => None,
                })
                .collect()
        });
        self.end_sessions(&under);
        self.remove_entity(worktree);
    }

    fn project_row(&self, project: EntityId) -> Option<Project> {
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Project(p) if p.id == project => Some(p.clone()),
                _ => None,
            })
        })
    }
}

/// One spelling of a path, so the same directory is the same row however it
/// was written down.
///
/// `canonicalize` is what resolves `..`, a drive letter's case and a symlink,
/// and on Windows it hands back a `\\?\` path — correct, and unreadable in a
/// tree. The prefix comes off again: it exists to get past `MAX_PATH`, and
/// every path we then hand to git or to a PTY is one a person could have typed.
pub fn tidy(path: &Path) -> io::Result<PathBuf> {
    let full = path.canonicalize().map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("there is no folder at {}: {e}", path.display()),
        )
    })?;
    Ok(strip_verbatim(&full))
}

#[cfg(windows)]
fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        // A UNC path keeps its prefix: `\\?\UNC\server\share` is not a path
        // anything else understands, and turning it into `UNC\server\share`
        // would be worse than leaving it.
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

#[cfg(not(windows))]
fn strip_verbatim(path: &Path) -> PathBuf {
    path.to_path_buf()
}

/// Whether two spellings name the same directory. Separators are levelled, a
/// trailing one is ignored, and on Windows so is case.
pub fn same_path(a: &str, b: &Path) -> bool {
    key(Path::new(a)) == key(b)
}

pub(crate) fn key(path: &Path) -> String {
    let text = strip_verbatim(path).to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/').to_string();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// What happened, plus anything that would not be put away — and what a
/// checkout left behind now is, which is the part a person will otherwise find
/// out by trying it: ownership died with the project's row, so the leftover
/// comes back as a checkout this app is no longer allowed to remove.
///
/// `what` alone when nothing was left behind.
fn add_trouble(what: &str, trouble: &[String]) -> String {
    if trouble.is_empty() {
        return what.to_string();
    }
    let (comes, rows) = if trouble.len() == 1 {
        ("it comes back", "a row")
    } else {
        ("they come back", "rows")
    };
    format!(
        "{what}. What could not be put away is still on disk — {}. \
         Add the project again and {comes} as {rows} this app may not remove.",
        trouble.join("; ")
    )
}

/// One line of it. Git's complaints are several lines long, and the panel that
/// shows this draws a string as a single line: an embedded newline arrives as a
/// control cell rather than a break, and it defeats the wrapping the panel
/// sizes itself by.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What to call a project: the folder's own name, or its whole path when it has
/// no name of its own — a drive root does not.
pub(crate) fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_directory_written_three_ways_is_one_row() {
        assert!(same_path("C:/code/app", Path::new("C:/code/app")));
        assert!(same_path("C:/code/app/", Path::new("C:/code/app")));
        if cfg!(windows) {
            assert!(same_path(r"C:\code\app", Path::new("C:/code/app")));
            assert!(same_path(r"c:\Code\App", Path::new("C:/code/app")));
        }
    }

    #[test]
    fn two_different_directories_are_not() {
        assert!(!same_path("C:/code/app", Path::new("C:/code/app2")));
        assert!(!same_path("/code/app", Path::new("/code")));
    }

    #[test]
    fn a_folder_that_is_not_there_says_so_in_words() {
        let e = tidy(Path::new("no-such-folder-anywhere-here")).expect_err("no such folder");
        assert!(e.to_string().starts_with("there is no folder at"), "{e}");
    }

    #[test]
    fn a_tidied_path_is_one_a_person_could_have_typed() {
        let here = tidy(Path::new(env!("CARGO_MANIFEST_DIR"))).expect("this crate is there");
        assert!(!here.to_string_lossy().starts_with(r"\\?\"), "{here:?}");
        assert!(here.join("Cargo.toml").is_file(), "{here:?}");
    }

    #[test]
    fn a_project_is_named_after_its_folder() {
        assert_eq!(name_of(Path::new("C:/code/workflow")), "workflow");
        assert_eq!(name_of(Path::new("/home/josh/app/")), "app");
    }
}
