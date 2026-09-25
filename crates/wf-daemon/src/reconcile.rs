//! Git has the last word on which checkouts exist (L2 M2.4).
//!
//! Every two seconds, for every project. Without this, a worktree made or
//! removed outside the app is invisible to it until a restart: a row for a
//! directory that is gone, or no row for one that is there.
//!
//! **Gated twice, because asking git is not free.** Running `git worktree list`
//! per project per two seconds is a process spawn per project per two seconds,
//! forever, on a machine that is also running agents. So the sweep asks only
//! when something says it is worth asking:
//!
//! * the repository's own `.git` has been written to since the last look —
//!   which is what `git worktree add` and `git worktree remove` both do; or
//! * a checkout we have a row for is no longer on disk. That is the `rm -rf`
//!   case, where nothing tells git anything and the mtime never moves, and it
//!   costs one `stat` per row to catch.
//!
//! Everything here runs on a blocking thread. The daemon's runtime is a single
//! thread (it is a supervisor, not a server), and a `git fetch` on it would
//! stop every pane on the screen.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use wf_core::proto::EntityId;

use crate::daemon::Daemon;

/// How long between sweeps. The plan's number, and it is about how long a
/// person will wait after `git worktree add` in another window before deciding
/// the app has not noticed.
pub const EVERY: Duration = Duration::from_secs(2);

/// What the last sweep saw of a project, so the next one can tell whether to
/// ask git anything.
type Stamps = HashMap<EntityId, Option<SystemTime>>;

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
        let stamp = written_at(Path::new(&project.path));
        let moved = before.get(&project.id) != Some(&stamp);
        // A row whose directory has gone. One `stat` each, and the only way the
        // `rm -rf` case is ever noticed.
        let vanished = daemon
            .worktrees_of(project.id)
            .iter()
            .any(|w| !Path::new(&w.path).exists());
        if moved || vanished {
            daemon.reconcile(project.id);
        }
        now.insert(project.id, stamp);
    }
    now
}

/// When this repository's bookkeeping was last written.
///
/// `.git` is a directory in a normal checkout and a file in a linked worktree;
/// adding or removing a worktree writes under `.git/worktrees`, which moves the
/// mtime of both it and its parent.
///
/// **And renaming a branch writes to the refs**, which is the other thing the
/// sweep has to notice (T10). It moves `.git`'s own mtime today, because
/// deleting the old ref takes a lock file beside it — but that is git's
/// implementation and not its promise, and the failure if it ever changes is
/// silent: a row that goes on showing a branch name nobody uses any more. So
/// the two places a rename certainly lands are stamped as well. `refs/heads`
/// gains and loses files for a loose rename, including the directory a nested
/// name lives in, and `packed-refs` is rewritten for a packed one. Two more
/// `stat`s per project per two seconds, and still no subprocess — asking git
/// is the whole of what this gate exists to avoid.
///
/// The latest of them all is the answer, and `None` — nothing there at all —
/// is a perfectly good stamp: it says "still not a repository", and it stops us
/// asking git about a plain folder every two seconds.
fn written_at(project: &Path) -> Option<SystemTime> {
    let git = project.join(".git");
    let mtime = |path: &Path| std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
    [
        git.clone(),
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
    fn a_folder_that_is_not_a_repository_has_no_stamp() {
        assert_eq!(written_at(&std::env::temp_dir()), None);
    }

    #[test]
    fn a_repository_has_one() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .expect("the repository root");
        assert!(written_at(here).is_some(), "{here:?}");
    }
}
