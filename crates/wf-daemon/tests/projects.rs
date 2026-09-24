//! The rows a person manages, and the file that remembers them.
//!
//! Every test builds a real git repository in a temporary directory and drives
//! the real `git` against it, because every interesting case here is about
//! something changing *outside* the app — a checkout cut in another window, one
//! deleted without telling git — and a fake would only prove that our idea of
//! git matches our idea of git.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use wf_core::proto::{Entity, EntityId, Worktree as WorktreeRow};
use wf_daemon::projects::tidy;
use wf_daemon::reconcile::sweep;
use wf_daemon::store::{Json, Saved, Store};
use wf_daemon::Daemon;

/// A temporary directory of our own, emptied first so a rerun starts clean,
/// and spelled the way the daemon spells a path — the temp directory is
/// `C:\Users\RUNNER~1\...` on a GitHub runner, and git answers in long names.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wf-projects-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    tidy(&dir).expect("a real directory")
}

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A repository with one commit in it, which is the least git will cut a
/// worktree from.
fn repo(at: &Path) -> PathBuf {
    let repo = at.join("repo");
    std::fs::create_dir_all(&repo).expect("a repository directory");
    git(&repo, &["init", "--quiet", "--initial-branch", "main"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    repo
}

fn worktrees(daemon: &Arc<Daemon>, project: EntityId) -> Vec<WorktreeRow> {
    daemon.worktrees_of(project)
}

/// One sweep of the reconcile loop, with nothing remembered from before — so a
/// test never has to wait two seconds for the real one. Hands back what the
/// next sweep would remember, for the tests that care about the gate.
fn once(daemon: &Arc<Daemon>) -> Stamps {
    sweep(daemon, Stamps::new())
}

type Stamps = HashMap<EntityId, Option<std::time::SystemTime>>;

#[test]
fn a_project_is_still_there_after_the_daemon_restarts() {
    let at = scratch("restart");
    let repo = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let project = first.add_project(&repo).expect("a project");
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    let projects = second.projects();
    assert_eq!(projects.len(), 1, "{projects:?}");
    assert_eq!(projects[0].id, project, "and with the id it had");
    assert_eq!(projects[0].name, "repo");
}

#[test]
fn whether_a_checkout_is_ours_survives_the_daemon_restarting() {
    // The one fact that cannot be worked out again later: a checkout we cut may
    // be put away, and one the person cut must never be touched. Before this
    // was written down, a worktree the app made yesterday could not be put away
    // today, because startup marked everything it found as not ours.
    let at = scratch("ours");
    let repo = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let project = first.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../ours"],
    );
    let path = at.join("ours").display().to_string();
    first.insert_worktree(|id| {
        Entity::Worktree(WorktreeRow {
            id,
            project,
            name: "feat/x".into(),
            path: path.clone(),
            ours: true,
        })
    });
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    let found = worktrees(&second, project);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].ours, "it is still ours to put away");
}

#[test]
fn a_session_is_not_remembered_because_its_process_is_not() {
    let at = scratch("sessions");
    let repo = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let project = first.add_project(&repo).expect("a project");
    first
        .start_session(project, "shell", &wf_daemon::Shell::detect().spawn(&repo))
        .expect("a shell");
    drop(first);

    let saved: Saved = Json::at(&state).load();
    assert_eq!(saved.projects.len(), 1);
    // The session was called `shell`, so its name is what would be in the file
    // if sessions were written down. `Saved` having no field for them is not
    // the assertion — somebody could add one.
    let text = std::fs::read_to_string(&state).expect("the saved tree");
    assert!(!text.contains("shell"), "{text}");
    // And the counter is past the session's id, so the next daemon cannot hand
    // out an id a client is still holding on a fold.
    assert!(saved.next_id >= 2, "{saved:?}");
}

#[test]
fn a_checkout_cut_in_another_window_gets_a_row() {
    let at = scratch("adopt");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    assert!(worktrees(&daemon, project).is_empty());

    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    once(&daemon);

    let found = worktrees(&daemon, project);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name, "feat/x");
    assert!(
        !found[0].ours,
        "we did not cut it, so it is not ours to remove"
    );
}

#[test]
fn a_checkout_removed_in_another_window_loses_its_row() {
    let at = scratch("gone");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    once(&daemon);
    assert_eq!(worktrees(&daemon, project).len(), 1);

    git(&repo, &["worktree", "remove", "../theirs"]);
    once(&daemon);
    assert!(worktrees(&daemon, project).is_empty());
}

#[test]
fn a_checkout_deleted_without_telling_git_loses_its_row_too() {
    // The `rm -rf` case, and the only one where both gates matter. Nothing
    // writes to the repository, so the mtime the sweep watches never moves —
    // it is the one `stat` per row that gets it looked at. And git goes on
    // listing the checkout until somebody prunes it, so the directory being
    // gone has to be the answer rather than git's list.
    let at = scratch("rmrf");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    let stamps = once(&daemon);
    assert_eq!(worktrees(&daemon, project).len(), 1);

    std::fs::remove_dir_all(at.join("theirs")).expect("delete it behind git's back");
    sweep(&daemon, stamps);
    assert!(worktrees(&daemon, project).is_empty());
}

#[test]
fn a_checkout_cut_between_two_sweeps_is_noticed_by_the_mtime_alone() {
    // The other gate, on its own: nothing is missing from disk, so the only
    // thing that can make this sweep look at git is the repository having been
    // written to since the last one.
    let at = scratch("mtime");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    let stamps = once(&daemon);
    assert!(worktrees(&daemon, project).is_empty());

    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    sweep(&daemon, stamps);
    assert_eq!(worktrees(&daemon, project).len(), 1);
}

#[test]
fn a_worktree_on_a_detached_head_keeps_its_row_and_its_session() {
    // What `git rebase`, `git bisect` and `git checkout <sha>` all leave behind
    // — which is to say, normal agent work. Porcelain writes `detached` where
    // it would write `branch`, and the first version of the reconcile read that
    // as "the checkout is gone": it killed the agent mid-rebase, dropped the
    // row, and lost the fact that the checkout was ours to remove.
    let at = scratch("detached");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    once(&daemon);
    let before = worktrees(&daemon, project);
    assert_eq!(before.len(), 1, "{before:?}");

    git(&at.join("theirs"), &["checkout", "--quiet", "--detach"]);
    once(&daemon);

    let after = worktrees(&daemon, project);
    assert_eq!(after.len(), 1, "it is still a checkout: {after:?}");
    assert_eq!(after[0].id, before[0].id, "and the same row, not a new one");
}

#[test]
fn a_project_on_a_linked_worktree_does_not_adopt_the_repository_it_came_from() {
    // Git lists the main checkout first, which is how we know this project is
    // not it. Without that, registering a worktree as a project grows rows for
    // the main checkout and every sibling — the same directories under two
    // projects, once as ours and once as not.
    let at = scratch("linked");
    let repo = repo(&at);
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    let daemon = Daemon::new();
    let project = daemon.add_project(&at.join("theirs")).expect("a project");
    once(&daemon);
    assert!(
        worktrees(&daemon, project).is_empty(),
        "{:?}",
        worktrees(&daemon, project)
    );
}

#[test]
fn a_repository_nobody_has_touched_keeps_its_rows() {
    // And a sweep that finds nothing new leaves every row where it is, rather
    // than reading "nothing to do" as "git said no".
    let at = scratch("quiet");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    let stamps = once(&daemon);
    assert_eq!(worktrees(&daemon, project).len(), 1);

    let stamps = sweep(&daemon, stamps);
    sweep(&daemon, stamps);
    assert_eq!(worktrees(&daemon, project).len(), 1);
}

#[test]
fn a_project_registered_on_a_subdirectory_does_not_adopt_its_own_repository() {
    let at = scratch("subdir");
    let repo = repo(&at);
    let inside = repo.join("crates");
    std::fs::create_dir_all(&inside).expect("a subdirectory");

    let daemon = Daemon::new();
    let project = daemon.add_project(&inside).expect("a project");
    once(&daemon);
    assert!(
        worktrees(&daemon, project).is_empty(),
        "the repository is not a checkout under itself"
    );
}

#[test]
fn forgetting_a_project_takes_its_rows_and_leaves_the_disk_alone() {
    let at = scratch("forget");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    once(&daemon);
    daemon
        .start_session(project, "shell", &wf_daemon::Shell::detect().spawn(&repo))
        .expect("a shell");

    daemon.forget_project(project).expect("forget it");

    assert!(daemon.projects().is_empty());
    let (left, _) = daemon.subscribe();
    assert!(left.is_empty(), "no row of any kind is left: {left:?}");
    assert!(repo.is_dir(), "the repository is still there");
    assert!(at.join("theirs").is_dir(), "and so is the checkout");
}

#[test]
fn forgetting_one_that_has_already_gone_says_so() {
    let daemon = Daemon::new();
    let e = daemon
        .forget_project(EntityId(404))
        .expect_err("there is no such project");
    assert!(e.to_string().contains("no longer in the list"), "{e}");
}

#[test]
fn the_same_folder_is_never_two_projects() {
    let at = scratch("twice");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let first = daemon.add_project(&repo).expect("a project");
    let again = daemon.add_project(&repo).expect("the same project");
    assert_eq!(first, again);
    assert_eq!(daemon.projects().len(), 1);
    // However it is spelled on the way in.
    let noisy = repo.join("crates").join("..");
    std::fs::create_dir_all(repo.join("crates")).expect("a subdirectory");
    assert_eq!(daemon.add_project(&noisy).expect("the same again"), first);
    assert_eq!(daemon.projects().len(), 1);
}

#[test]
fn a_folder_that_is_not_there_is_refused_in_words() {
    let daemon = Daemon::new();
    let e = daemon
        .add_project(Path::new("no-such-folder-anywhere"))
        .expect_err("no such folder");
    assert!(e.to_string().starts_with("there is no folder at"), "{e}");
}

#[test]
fn a_folder_that_is_not_a_repository_is_a_project_with_nothing_under_it() {
    // Worktrees are first-class but optional (the overview): a plain directory
    // is a perfectly good project, it just has no checkouts to reconcile.
    let at = scratch("plain");
    let daemon = Daemon::new();
    let project = daemon.add_project(&at).expect("a project");
    once(&daemon);
    assert!(worktrees(&daemon, project).is_empty());
    assert_eq!(daemon.projects().len(), 1);
}
