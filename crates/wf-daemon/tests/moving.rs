//! Moving a project's folder, and what has to go with it.
//!
//! Real folders, real git and the real binary: every way a move goes wrong is
//! something outside the app noticing a path that is no longer true — git
//! failing to find a checkout, the CLI listing no history — and only the real
//! things notice.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;

use wf_agent::conversations::slug;
use wf_core::proto::EntityId;
use wf_core::transport;
use wf_daemon::projects::{same_path, tidy};
use wf_daemon::store::{Json, Saved, Store};
use wf_daemon::{run, Daemon};

const PATIENCE: Duration = Duration::from_secs(30);

/// A temporary directory of our own, emptied first so a rerun starts clean.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wf-moving-{test}-{}", std::process::id()));
    for attempt in 0..5u32 {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => break,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) if attempt == 4 => panic!("could not empty {}: {e}", dir.display()),
            Err(_) => std::thread::sleep(Duration::from_millis(200 * u64::from(attempt + 1))),
        }
    }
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

/// A repository with one commit in it.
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

fn path_of(daemon: &Arc<Daemon>, project: EntityId) -> String {
    daemon
        .projects()
        .into_iter()
        .find(|p| p.id == project)
        .expect("the project")
        .path
}

#[test]
fn the_folder_and_its_row_move_and_the_next_daemon_finds_it_there() {
    let at = scratch("row");
    let repo = repo(&at);
    let state = at.join("state.json");
    let daemon = Daemon::with_store(Arc::new(Json::at(&state)));
    let project = daemon.add_project(&repo).expect("a project");
    let to = at.join("work").join("app");

    daemon.move_project(project, &to).expect("moved");

    assert!(to.join(".git").is_dir(), "the folder is at its new place");
    assert!(!repo.exists(), "and not at its old one");
    assert!(same_path(&path_of(&daemon, project), &to));
    let saved: Saved = Json::at(&state).load();
    assert!(same_path(&saved.projects[0].path, &to), "{saved:?}");
    assert_eq!(saved.projects[0].name, "app", "named after its new folder");
}

#[test]
fn checkouts_inside_and_beside_it_still_work_and_their_rows_follow() {
    let at = scratch("links");
    let repo = repo(&at);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "inside",
            ".worktrees/inside",
        ],
    );
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "beside", "../beside"],
    );
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    assert_eq!(daemon.worktrees_of(project).len(), 2);
    let to = at.join("work").join("app");

    daemon.move_project(project, &to).expect("moved");

    // Each end of each link answers: the repository lists both checkouts where
    // they are now, and each checkout finds its repository.
    let listed = git(&to, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains("prunable"), "{listed}");
    git(
        &to.join(".worktrees").join("inside"),
        &["status", "--short"],
    );
    git(&at.join("beside"), &["status", "--short"]);
    let rows = daemon.worktrees_of(project);
    let inside = rows.iter().find(|w| w.name == "inside").expect("its row");
    assert!(
        same_path(&inside.path, &to.join(".worktrees").join("inside")),
        "{rows:?}"
    );
    let beside = rows.iter().find(|w| w.name == "beside").expect("its row");
    assert!(same_path(&beside.path, &at.join("beside")), "{rows:?}");
}

#[test]
fn a_linked_checkout_moved_on_its_own_still_finds_its_repository() {
    let at = scratch("linked");
    let repo = repo(&at);
    git(
        &repo,
        &["worktree", "add", "--quiet", "-b", "side", "../side"],
    );
    let daemon = Daemon::new();
    let project = daemon.add_project(&at.join("side")).expect("a project");
    let to = at.join("elsewhere").join("side");

    daemon.move_project(project, &to).expect("moved");

    git(&to, &["status", "--short"]);
    let listed = git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains("prunable"), "{listed}");
}

#[test]
fn its_conversations_go_with_it() {
    let at = scratch("history");
    let repo = repo(&at);
    let config = at.join("config");
    let kept = config
        .join("projects")
        .join(slug(&repo.display().to_string()));
    std::fs::create_dir_all(kept.join("memory")).expect("a conversations directory");
    let line = serde_json::json!({ "type": "user", "cwd": repo.display().to_string() });
    std::fs::write(kept.join("a.jsonl"), format!("{line}\n")).expect("a transcript");
    let daemon = Daemon::new();
    daemon.with_conversations_in(config.clone());
    let project = daemon.add_project(&repo).expect("a project");
    let to = at.join("work").join("app");

    daemon.move_project(project, &to).expect("moved");

    let now = config
        .join("projects")
        .join(slug(&to.display().to_string()));
    assert!(now.join("a.jsonl").is_file(), "the transcript followed");
    assert!(now.join("memory").is_dir(), "and the memory with it");
    assert!(!kept.exists());
}

#[test]
fn a_folder_with_something_running_in_it_is_refused_and_stays_put() {
    let at = scratch("running");
    let repo = repo(&at);
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    daemon
        .start_session(project, "shell", &wf_daemon::Shell::detect().spawn(&repo))
        .expect("a shell");

    let e = daemon
        .move_project(project, &at.join("work").join("app"))
        .expect_err("refused");

    assert!(e.to_string().contains("still running"), "{e}");
    assert!(repo.join(".git").is_dir(), "nothing moved");
    assert!(same_path(&path_of(&daemon, project), &repo));
    daemon.shutdown();
}

#[test]
fn a_destination_that_is_already_there_is_refused() {
    let at = scratch("taken");
    let repo = repo(&at);
    let taken = at.join("taken");
    std::fs::create_dir_all(&taken).expect("a folder in the way");
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");

    let e = daemon.move_project(project, &taken).expect_err("refused");

    assert!(e.to_string().contains("already there"), "{e}");
    assert!(repo.join(".git").is_dir(), "nothing moved");
}

#[test]
fn a_folder_inside_a_bigger_repository_is_refused() {
    let at = scratch("inner");
    let repo = repo(&at);
    let inner = repo.join("crates");
    std::fs::create_dir_all(&inner).expect("a subfolder");
    let daemon = Daemon::new();
    let project = daemon.add_project(&inner).expect("a project");

    let e = daemon
        .move_project(project, &at.join("crates"))
        .expect_err("refused");

    assert!(e.to_string().contains("inside the repository"), "{e}");
    assert!(inner.is_dir(), "nothing moved");
}

/// `wf-daemon move`, the real binary against a daemon serving on a test
/// address: the way the cleanup script asks.
fn ask(instance: &str, folder: &Path, to: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_wf-daemon"))
        .arg("move")
        .arg(folder)
        .arg(to)
        .env("WORKFLOW_INSTANCE", instance)
        .stdin(Stdio::null())
        .output()
        .expect("wf-daemon runs")
}

#[tokio::test]
async fn a_script_can_ask_and_the_exit_code_says_what_happened() {
    let at = scratch("script");
    let repo = repo(&at);
    let stranger = at.join("stranger");
    std::fs::create_dir_all(&stranger).expect("a folder that is no project");
    let instance = format!("moving-e2e-{}", std::process::id());
    let listener = transport::bind(&transport::address(&instance)).expect("bind");
    let daemon = Daemon::new();
    let project = daemon.add_project(&repo).expect("a project");
    let (stop, stopped) = oneshot::channel::<()>();
    let served = tokio::spawn(run(listener, Arc::clone(&daemon), async {
        let _ = stopped.await;
    }));
    let to = at.join("work").join("app");

    let (i, r, t, s) = (instance.clone(), repo.clone(), to.clone(), stranger.clone());
    let (moved, not_ours) = timeout(
        PATIENCE,
        tokio::task::spawn_blocking(move || {
            (ask(&i, &r, &t), ask(&i, &s, &t.with_file_name("other")))
        }),
    )
    .await
    .expect("answered in time")
    .expect("the asking finished");

    assert_eq!(
        moved.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&moved.stderr)
    );
    assert!(same_path(&path_of(&daemon, project), &to));
    assert_eq!(not_ours.status.code(), Some(3), "not a project here");
    assert!(stranger.is_dir(), "and left alone");
    assert!(daemon
        .projects()
        .iter()
        .all(|p| !same_path(&p.path, &stranger)));

    let _ = stop.send(());
    let _ = timeout(PATIENCE, served).await;
}

#[test]
fn with_no_daemon_to_ask_the_script_is_told_so_and_nothing_moves() {
    let at = scratch("nobody");
    let repo = repo(&at);
    let out = ask(
        &format!("moving-nobody-{}", std::process::id()),
        &repo,
        &at.join("work").join("app"),
    );
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    assert!(repo.join(".git").is_dir());
}
