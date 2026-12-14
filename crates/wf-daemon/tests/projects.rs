//! The rows a person manages, and the file that remembers them.
//!
//! Every test builds a real git repository in a temporary directory and drives
//! the real `git` against it, because every interesting case here is about
//! something changing *outside* the app — a checkout cut in another window, one
//! deleted without telling git — and a fake would only prove that our idea of
//! git matches our idea of git.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use wf_core::proto::{Entity, EntityId, Worktree as WorktreeRow};
use wf_daemon::projects::tidy;
use wf_daemon::reconcile::{sweep, Stamps};
use wf_daemon::store::{Json, Saved, Store};
use wf_daemon::Daemon;

/// A temporary directory of our own, emptied first so a rerun starts clean,
/// and spelled the way the daemon spells a path — the temp directory is
/// `C:\Users\RUNNER~1\...` on a GitHub runner, and git answers in long names.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wf-projects-{test}-{}", std::process::id()));
    // **Emptied loudly.** Process ids are reused, and a run that has been given
    // one of last week's finds that run's directory sitting there — so a
    // removal that quietly fails leaves a repository and a checkout from
    // another run for this one to trip over, somewhere much later and with a
    // message about git rather than about this. Windows also hands back
    // ACCESS_DENIED while a scanner still has a handle inside one, which is
    // the same patience `worktree::remove` needs and for the same reason.
    for attempt in 0..5u32 {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) if attempt == 4 => panic!("could not empty {}: {e}", dir.display()),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(
                200 * u64::from(attempt + 1),
            )),
        }
    }
    std::fs::create_dir_all(&dir).expect("a scratch directory");
    tidy(&dir).expect("a real directory")
}

/// Whether a directory is there, with a moment's patience.
///
/// Every use of this is about a directory git created seconds earlier, and
/// Windows fails a metadata query *outright* — not "no", an error, which
/// `is_dir` reports as `false` — while a scanner still has the directory open.
/// A directory that is really gone is still gone after the wait, so the
/// patience weakens no assertion and takes a class of Windows flake out of
/// this file.
fn still_there(path: &Path) -> bool {
    for _ in 0..10 {
        if path.is_dir() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    path.is_dir()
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

    daemon.forget_project(project, false).expect("forget it");

    assert!(daemon.projects().is_empty());
    let (left, _) = daemon.subscribe();
    assert!(left.is_empty(), "no row of any kind is left: {left:?}");
    assert!(still_there(&repo), "the repository is still there");
    assert!(still_there(&at.join("theirs")), "and so is the checkout");
}

#[test]
fn forgetting_one_that_has_already_gone_says_so() {
    let daemon = Daemon::new();
    let e = daemon
        .forget_project(EntityId(404), false)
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

/// A checkout on disk that the app cut, with the row that says so. `git` makes
/// the checkout and we write the row, because the app's own cut goes through a
/// harness and an agent and neither of those is what is under test here.
fn ours(daemon: &Arc<Daemon>, repo: &Path, at: &Path, branch: &str, dir: &str) {
    let project = daemon
        .project_at(repo)
        .expect("a project on the repository");
    git(
        repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            branch,
            &format!("../{dir}"),
        ],
    );
    let path = at.join(dir).display().to_string();
    daemon.insert_worktree(|id| {
        Entity::Worktree(WorktreeRow {
            id,
            project,
            name: branch.into(),
            path: path.clone(),
            ours: true,
        })
    });
}

#[test]
fn forgetting_a_project_can_put_the_checkouts_we_cut_away_first() {
    // The whole of T9. The row is the only place "we cut this one" lives and it
    // is about to go, so forgetting is the last moment the app can act on it —
    // and it only acts because it was asked to, in the confirmation.
    let at = scratch("spend");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    ours(&daemon, &repo, &at, "feat/x", "ours");
    assert!(still_there(&at.join("ours")));

    daemon.forget_project(project, true).expect("forget it");

    assert!(daemon.projects().is_empty());
    assert!(
        !at.join("ours").exists(),
        "the checkout we cut was put away on the way out"
    );
    assert!(still_there(&repo), "and the repository itself is untouched");
}

#[test]
fn forgetting_without_being_asked_still_leaves_every_byte_where_it_is() {
    // The promise the other wording makes, with the opt-in sitting right next
    // to it: unticked has to mean exactly what it always meant.
    let at = scratch("unspent");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    ours(&daemon, &repo, &at, "feat/x", "ours");

    daemon.forget_project(project, false).expect("forget it");

    assert!(daemon.projects().is_empty());
    assert!(still_there(&at.join("ours")), "nothing on disk was touched");
}

#[test]
fn a_checkout_we_did_not_cut_is_left_alone_even_when_the_box_is_ticked() {
    // The asymmetry the ownership bit exists for, at the one moment ownership
    // is ever spent: ticking the box buys the app nothing it did not already
    // have a claim on.
    let at = scratch("theirs-too");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    ours(&daemon, &repo, &at, "feat/x", "ours");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/y", "../theirs"],
    );
    once(&daemon);
    assert_eq!(worktrees(&daemon, project).len(), 2);

    daemon.forget_project(project, true).expect("forget it");

    assert!(!at.join("ours").exists(), "ours went");
    assert!(still_there(&at.join("theirs")), "and theirs did not");
}

#[test]
fn a_checkout_that_will_not_go_says_so_and_the_project_goes_anyway() {
    // A confirmed forget is a confirmed forget: the row goes either way. But
    // the person asked for the checkouts to be put away and is entitled to
    // know it did not all work, so what failed comes back in words.
    let at = scratch("stuck");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    // A directory git has never heard of, with a row claiming we cut it:
    // `git worktree remove` refuses it and the directory is still there
    // afterwards, which is exactly the shape of a removal blocked by a file
    // lock on Windows.
    let stuck = at.join("stuck");
    std::fs::create_dir_all(&stuck).expect("a directory");
    let path = stuck.display().to_string();
    daemon.insert_worktree(|id| {
        Entity::Worktree(WorktreeRow {
            id,
            project,
            name: "feat/stuck".into(),
            path: path.clone(),
            ours: true,
        })
    });

    let told = daemon
        .forget_project(project, true)
        .expect_err("it could not all be done");

    assert!(told.to_string().contains("feat/stuck"), "{told}");
    assert!(told.to_string().contains("still on disk"), "{told}");
    // And what that leaves, which is the thing a reasonable person will
    // otherwise discover by adding the project back and being refused.
    assert!(
        told.to_string()
            .contains("Add the project again and it comes back as a row this app may not remove"),
        "{told}"
    );
    // Git's complaint is several lines long; the panel that shows this draws
    // one line, so an embedded newline would arrive as a control cell.
    assert!(!told.to_string().contains('\n'), "{told}");
    assert!(
        daemon.projects().is_empty(),
        "the project went off the list all the same"
    );
    assert!(still_there(&stuck), "and the directory is still there");
}

#[test]
fn a_branch_renamed_in_another_window_renames_the_row() {
    // T10. The name used to be whatever the checkout was called the moment it
    // was discovered, for ever — and the sweep has to notice, or nothing asks
    // git in the first place, so this goes through the gate rather than round
    // it.
    let at = scratch("renamed");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    let stamps = once(&daemon);
    let before = worktrees(&daemon, project);
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(before[0].name, "feat/x");

    git(&at.join("theirs"), &["branch", "--move", "feat/y"]);
    sweep(&daemon, stamps);

    let after = worktrees(&daemon, project);
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(after[0].name, "feat/y", "the row follows the branch");
    assert_eq!(after[0].id, before[0].id, "and it is the same row");
}

#[test]
fn a_checkout_on_no_branch_goes_on_showing_the_last_name_it_had() {
    // The chosen trade: a rebase leaves a checkout with nothing but a commit
    // id, and a row that turned into eight hex digits and back every time an
    // agent tidied its history would be worse than one that lags for a minute.
    // The rename comes first, so this cannot pass by never refreshing anything.
    let at = scratch("detached-name");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    let theirs = at.join("theirs");
    let stamps = once(&daemon);

    git(&theirs, &["branch", "--move", "feat/y"]);
    let stamps = sweep(&daemon, stamps);
    assert_eq!(worktrees(&daemon, project)[0].name, "feat/y");

    git(&theirs, &["checkout", "--quiet", "--detach"]);
    sweep(&daemon, stamps);

    let after = worktrees(&daemon, project);
    assert_eq!(after.len(), 1, "{after:?}");
    assert_eq!(
        after[0].name, "feat/y",
        "a bare commit id is not a name: {after:?}"
    );
}

#[test]
fn a_rename_seen_once_does_not_have_to_be_seen_again() {
    // Written down with the rest of the row, so the next daemon starts from the
    // name this one learned rather than from the one it was discovered with.
    let at = scratch("renamed-restart");
    let repo = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let project = first.add_project(&repo).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../theirs"],
    );
    let stamps = once(&first);
    git(&at.join("theirs"), &["branch", "--move", "feat/y"]);
    sweep(&first, stamps);
    assert_eq!(worktrees(&first, project)[0].name, "feat/y");
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    let found = worktrees(&second, project);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name, "feat/y");
}

/// A row for a checkout we cut, under whichever project is given. Used by the
/// shape tests, where the project is not the repository's own root and so
/// adopts nothing — the only rows it can have are ones we made.
fn our_row(daemon: &Arc<Daemon>, project: EntityId, branch: &str, path: &Path) {
    let path = path.display().to_string();
    daemon.insert_worktree(|id| {
        Entity::Worktree(WorktreeRow {
            id,
            project,
            name: branch.into(),
            path: path.clone(),
            ours: true,
        })
    });
}

#[test]
fn a_project_on_a_subdirectory_still_notices_a_rename() {
    // There is no `.git` under `repo/crates`, so the gate used to stamp `None`
    // for ever: one sweep at startup and then nothing, whatever happened in the
    // repository afterwards. Through the gate with real stamps, which is the
    // only way this shape's hole is visible.
    let at = scratch("subdir-gate");
    let repo = repo(&at);
    let inside = repo.join("crates");
    std::fs::create_dir_all(&inside).expect("a subdirectory");
    let daemon = Daemon::new();
    let project = daemon.add_project(&inside).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../ours"],
    );
    our_row(&daemon, project, "feat/x", &at.join("ours"));
    let stamps = once(&daemon);

    git(&at.join("ours"), &["branch", "--move", "feat/y"]);
    sweep(&daemon, stamps);

    let found = worktrees(&daemon, project);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name, "feat/y", "{found:?}");
}

#[test]
fn a_project_on_a_linked_worktree_still_notices_a_rename() {
    // Here `<project>/.git` is a *file*, written once when the worktree was cut
    // and never touched again, so its mtime was a constant and the gate never
    // opened. This app registers the worktrees it cuts, so this is an everyday
    // shape rather than an odd one.
    let at = scratch("linked-gate");
    let repo = repo(&at);
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/home", "../home"],
    );
    let home = at.join("home");
    assert!(home.join(".git").is_file(), "a linked worktree's .git");

    let daemon = Daemon::new();
    let project = daemon.add_project(&home).expect("a project");
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "feat/x", "../ours"],
    );
    our_row(&daemon, project, "feat/x", &at.join("ours"));
    let stamps = once(&daemon);

    git(&at.join("ours"), &["branch", "--move", "feat/y"]);
    sweep(&daemon, stamps);

    let found = worktrees(&daemon, project);
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].name, "feat/y", "{found:?}");
}

#[test]
fn the_order_projects_were_put_in_survives_the_daemon_restarting() {
    let at = scratch("order");
    let first_repo = repo(&at);
    let second_repo = repo(&at.join("other"));
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let a = first.add_project(&first_repo).expect("a project");
    let b = first.add_project(&second_repo).expect("another");
    // A project left out of the order keeps its place after the ones named, and
    // an id nobody has heard of is ignored rather than refused.
    first.order_projects(&[b, EntityId(999)]);
    let ids = |d: &Arc<Daemon>| d.projects().into_iter().map(|p| p.id).collect::<Vec<_>>();
    assert_eq!(ids(&first), [b, a]);
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    assert_eq!(ids(&second), [b, a], "and it is the order after a restart");
}

#[test]
fn a_project_put_away_for_later_is_still_away_after_the_daemon_restarts() {
    let at = scratch("later");
    let first_repo = repo(&at);
    let second_repo = repo(&at.join("other"));
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let a = first.add_project(&first_repo).expect("a project");
    let b = first.add_project(&second_repo).expect("another");
    assert!(first.set_later(b, true));
    assert!(
        !first.set_later(EntityId(999), true),
        "nobody has heard of it"
    );
    let later = |d: &Arc<Daemon>| {
        d.projects()
            .into_iter()
            .filter(|p| p.later)
            .map(|p| p.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(later(&first), [b]);
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    assert_eq!(later(&second), [b], "and it is still away after a restart");
    assert!(second.set_later(b, false));
    assert!(later(&second).is_empty());
    let _ = a;
}

#[test]
fn an_archived_project_is_still_archived_after_the_daemon_restarts() {
    let at = scratch("archived");
    let first_repo = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let a = first.add_project(&first_repo).expect("a project");
    assert!(first.set_archived(a, true));
    assert!(
        !first.set_archived(EntityId(999), true),
        "nobody has heard of it"
    );
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    let archived = |d: &Arc<Daemon>| d.projects().into_iter().any(|p| p.id == a && p.archived);
    assert!(
        archived(&second),
        "and it is still archived after a restart"
    );
    assert!(second.set_archived(a, false));
    assert!(!archived(&second));
}

#[test]
fn a_muted_project_is_still_muted_after_the_daemon_restarts() {
    let at = scratch("muted");
    let first_repo = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let a = first.add_project(&first_repo).expect("a project");
    assert!(first.set_muted(a, true));
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    let muted = |d: &Arc<Daemon>| d.projects().into_iter().any(|p| p.id == a && p.muted);
    assert!(muted(&second), "and it is still muted after a restart");
    assert!(second.set_muted(a, false));
    assert!(!muted(&second));
}

#[test]
fn a_project_marked_top_priority_is_still_marked_after_the_daemon_restarts() {
    let at = scratch("priority");
    let first_repo = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let a = first.add_project(&first_repo).expect("a project");
    assert!(first.set_priority(a, true));
    assert!(
        !first.set_priority(EntityId(999), true),
        "nobody has heard of it"
    );
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    let marked = |d: &Arc<Daemon>| d.projects().into_iter().any(|p| p.id == a && p.priority);
    assert!(marked(&second), "and it is still marked after a restart");
    assert!(second.set_priority(a, false));
    assert!(!marked(&second));
}

#[test]
fn working_in_another_app_does_not_survive_the_daemon_restarting() {
    let at = scratch("elsewhere");
    let repo_dir = repo(&at);
    let state = at.join("state.json");

    let first = Daemon::with_store(Arc::new(Json::at(&state)));
    let a = first.add_project(&repo_dir).expect("a project");
    assert!(first.set_elsewhere(a, true, 1_000_000));
    // Written down by something else changing, which is when it would leak.
    assert!(first.set_later(a, true));
    drop(first);

    let second = Daemon::with_store(Arc::new(Json::at(&state)));
    let p = second
        .projects()
        .into_iter()
        .find(|p| p.id == a)
        .expect("it");
    assert_eq!(p.elsewhere, 0, "nobody vouches for time the daemon missed");
    assert!(p.later, "while the marks that are kept still are");
}

#[test]
fn a_project_says_where_its_code_lives_online_and_follows_a_change() {
    // M3.27: how another machine's copy of it is recognised.
    let at = scratch("home");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    assert_eq!(daemon.projects()[0].home, "", "no origin, no home");

    git(
        &repo,
        &[
            "remote",
            "add",
            "origin",
            "https://someone:secret@github.com/Owner/Thing.git",
        ],
    );
    daemon.reconcile(project);
    assert_eq!(daemon.projects()[0].home, "github.com/owner/thing");

    git(
        &repo,
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:Owner/Other.git",
        ],
    );
    daemon.reconcile(project);
    assert_eq!(daemon.projects()[0].home, "github.com/owner/other");
}
