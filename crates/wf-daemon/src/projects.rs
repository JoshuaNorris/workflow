//! The rows a person manages: projects, and the checkouts git says are under
//! them.
//!
//! Three verbs. **Adding** one is a person pointing at a folder. **Forgetting**
//! one takes the row away and touches nothing on disk — the opposite of putting
//! a worktree away, and the confirmation in the app says so, because a person
//! about to remove a project from a list should never have to wonder which of
//! the two they are doing. **Reconciling** is git having the last word on which
//! checkouts exist, which is the only way a worktree made or removed outside
//! this app is ever noticed.
//!
//! Paths are compared, not trusted. Git answers in forward slashes even on
//! Windows, we build paths with backslashes, and Windows does not care about
//! case — so three spellings of one directory reach this file and all three
//! have to mean the same row.

use std::io;
use std::path::{Path, PathBuf};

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
        let path = tidy(path)?;
        if !path.is_dir() {
            return Err(io::Error::other(format!(
                "{} is not a folder",
                path.display()
            )));
        }
        if let Some(already) = self.project_at(&path) {
            return Ok(already);
        }
        let name = name_of(&path);
        let text = path.display().to_string();
        let id = self.insert(|id| {
            Entity::Project(Project {
                id,
                name,
                path: text,
            })
        });
        // A repository with checkouts already cut gets its rows now rather than
        // in up to two seconds' time.
        self.reconcile(id);
        Ok(id)
    }

    /// The project on this folder, if there is one.
    pub fn project_at(&self, path: &Path) -> Option<EntityId> {
        let path = tidy(path).unwrap_or_else(|_| path.to_path_buf());
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Project(p) if same_path(&p.path, &path) => Some(p.id),
                _ => None,
            })
        })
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
    /// cut, not a branch. Reclaiming a worktree is the verb that removes
    /// something, and it is a different one.
    pub fn forget_project(&self, project: EntityId) -> io::Result<()> {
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
            return Err(io::Error::other("that project is no longer in the list"));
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
        for session in under {
            self.end_session(session);
        }
        for worktree in worktrees {
            self.remove_entity(worktree);
        }
        self.remove_entity(project);
        Ok(())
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
        let Ok(found) = worktree::list(&root) else {
            return;
        };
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

        // **Only the repository itself takes in strangers.** Git lists the main
        // checkout first, so that is how we know. A project registered *on* a
        // linked worktree would otherwise grow a row for the main checkout and
        // for every sibling worktree of the repository — the same directories
        // appearing under two projects, once as ours and once as not, which is
        // a tree that lies and a "put away" that is accepted from one row and
        // refused from the other. Rows we cut ourselves are kept either way:
        // they are in the list above, which is what decides removals.
        if !found
            .first()
            .is_some_and(|main| same_path(&row.path, &main.path))
        {
            return;
        }
        let known = self.worktrees_of(project);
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
        for session in under {
            self.end_session(session);
        }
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

fn key(path: &Path) -> String {
    let text = strip_verbatim(path).to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/').to_string();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text
    }
}

/// What to call a project: the folder's own name, or its whole path when it has
/// no name of its own — a drive root does not.
fn name_of(path: &Path) -> String {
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
