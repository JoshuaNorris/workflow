//! Git has the last word on which checkouts exist (L2 M2.4).
//!
//! Every two seconds, for every project. Without this, a worktree made or
//! removed outside the app is invisible to it until a restart: a row for a
//! directory that is gone, no row for one that is there, or a row still called
//! after a branch that was renamed hours ago.
//!
//! **Gated twice, because asking git is not free.** Running `git worktree list`
//! per project per two seconds is a process spawn per project per two seconds,
//! forever, on a machine that is also running agents. So the sweep asks only
//! when something says it is worth asking:
//!
//! * the repository's bookkeeping has been written to since the last look —
//!   which is what `git worktree add`, `git worktree remove` and `git branch
//!   -m` all do; or
//! * a checkout we have a row for is no longer on disk. That is the `rm -rf`
//!   case, where nothing tells git anything and the mtime never moves, and it
//!   costs one `stat` per row to catch.
//!
//! **Where that bookkeeping is has to be asked, once.** The first cut of this
//! watched `<project>/.git`, which is only the right place when a project is
//! registered on the repository's own root. Registered on a subdirectory there
//! is no `.git` there at all; registered on a linked worktree there is a `.git`
//! *file* that never changes again. In both shapes the gate stamped the same
//! value for ever and never opened, so after the very first sweep neither ever
//! heard about a worktree added, removed or renamed. Neither shape is exotic
//! here — this app registers the worktrees it cuts. So the common git directory
//! is resolved per project with one `git rev-parse`, and remembered, because it
//! does not move.
//!
//! Everything here runs on a blocking thread. The daemon's runtime is a single
//! thread (it is a supervisor, not a server), and a `git fetch` on it would
//! stop every pane on the screen.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use wf_agent::worktree;
use wf_core::proto::EntityId;

use crate::daemon::Daemon;

/// How long between sweeps. The plan's number, and it is about how long a
/// person will wait after `git worktree add` in another window before deciding
/// the app has not noticed.
pub const EVERY: Duration = Duration::from_secs(2);

/// What the last sweep learned about a project, so the next one can tell
/// whether to ask git anything.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Seen {
    /// The repository's common git directory, or `None` for a folder that is
    /// not in a repository at all. An entry existing at all means the question
    /// has been asked, which is what stops it being asked every two seconds
    /// about a plain folder.
    git: Option<PathBuf>,
    /// When that directory was last written to.
    stamp: Option<SystemTime>,
}

/// What every project's last sweep learned, carried to the next one.
pub type Stamps = HashMap<EntityId, Seen>;

/// Keep the rows and git in agreement, for as long as the daemon runs.
pub async fn reconcile(daemon: Arc<Daemon>) {
    let mut stamps = Stamps::new();
    loop {
        let this = Arc::clone(&daemon);
        let taken = std::mem::take(&mut stamps);
        // The first sweep is immediate: a daemon starting up should have its
        // checkouts before anyone has drawn a frame, not two seconds later.
        stamps = tokio::task::spawn_blocking(move || sweep(&this, taken))
            .await
            .unwrap_or_default();
        tokio::time::sleep(EVERY).await;
    }
}

/// One pass over every project. Returns what to remember for the next one.
pub fn sweep(daemon: &Arc<Daemon>, before: Stamps) -> Stamps {
    let mut now = Stamps::new();
    for project in daemon.projects() {
        let path = PathBuf::from(&project.path);
        let git = git_dir(&path, before.get(&project.id));
        let stamp = git.as_deref().and_then(written_at);
        let moved = before.get(&project.id).map(|seen| &seen.stamp) != Some(&stamp);
        // A row whose directory has gone. One `stat` each, and the only way the
        // `rm -rf` case is ever noticed.
        let vanished = daemon
            .worktrees_of(project.id)
            .iter()
            .any(|w| !Path::new(&w.path).exists());
        if moved || vanished {
            daemon.reconcile(project.id);
        }
        now.insert(project.id, Seen { git, stamp });
    }
    now
}

/// The repository this project is in, asked of git once and then remembered.
///
/// A folder that turned out not to be in a repository is remembered as such
/// and not asked about again — otherwise a plain folder on the list costs a
/// process spawn every two seconds, which is the whole thing this gate exists
/// to prevent. It is asked again the moment a `.git` appears beside it, so
/// `git init` or a clone into a registered folder is still noticed; that costs
/// one `stat`.
fn git_dir(project: &Path, before: Option<&Seen>) -> Option<PathBuf> {
    match before {
        Some(Seen { git: Some(dir), .. }) => Some(dir.clone()),
        Some(Seen { git: None, .. }) if !project.join(".git").exists() => None,
        _ => worktree::common_dir(project).ok(),
    }
}

/// When this repository's bookkeeping was last written.
///
/// Adding or removing a worktree writes under `worktrees/`, which moves the
/// mtime of both it and its parent.
///
/// **And renaming a branch writes to the refs**, which is the other thing the
/// sweep has to notice (T10). It moves the git directory's own mtime today,
/// because deleting the old ref takes a lock file beside it — but that is
/// git's implementation and not its promise, and the failure if it ever
/// changes is silent: a row that goes on showing a branch name nobody uses any
/// more. So the two places a rename certainly lands are stamped as well.
/// `refs/heads` gains and loses files for a loose rename, including the
/// directory a nested name lives in, and `packed-refs` is rewritten for a
/// packed one. Four `stat`s per project per two seconds, and no subprocess —
/// asking git is the whole of what this gate exists to avoid.
///
/// The latest of them all is the answer.
fn written_at(git: &Path) -> Option<SystemTime> {
    let mtime = |path: &Path| std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
    [
        git.to_path_buf(),
        git.join("worktrees"),
        git.join("refs").join("heads"),
        git.join("packed-refs"),
    ]
    .iter()
    .filter_map(|path| mtime(path))
    .max()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_that_is_not_a_repository_has_no_git_directory() {
        assert_eq!(git_dir(&std::env::temp_dir(), None), None);
    }

    #[test]
    fn a_project_registered_on_a_subdirectory_finds_the_repository_above_it() {
        // `<project>/.git` does not exist here, which is the shape the first
        // cut of this gate stamped `None` for ever and so never looked at
        // again.
        let sub = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        assert!(!sub.join(".git").exists(), "{sub:?}");
        let git = git_dir(&sub, None).expect("the repository above it");
        assert!(git.exists(), "{git:?}");
        assert!(written_at(&git).is_some(), "{git:?}");
    }

    #[test]
    fn a_folder_already_known_not_to_be_a_repository_is_not_asked_about_again() {
        // The negative is remembered, or a plain folder on the list costs a
        // process spawn every two seconds for as long as the daemon runs. Asked
        // about a directory that really is inside a repository, so the answer
        // can only be `None` because the question was not put again.
        let sub = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let asked = Seen {
            git: None,
            stamp: None,
        };
        assert_eq!(git_dir(&sub, Some(&asked)), None);
    }

    #[test]
    fn a_git_appearing_beside_a_plain_folder_is_asked_about_again() {
        // What `git init` or a clone into a registered folder looks like from
        // here, and the reason the negative is not remembered for ever.
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("the repository root");
        assert!(root.join(".git").exists(), "{root:?}");
        let asked = Seen {
            git: None,
            stamp: None,
        };
        assert!(git_dir(root, Some(&asked)).is_some(), "{root:?}");
    }
}
