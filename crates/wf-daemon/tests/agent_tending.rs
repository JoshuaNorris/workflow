//! **What is done to a supervised session**, once it is running: talking to
//! it without attaching, the file it was launched with going when it does, and
//! the checkout a task was given being cut and put back.
//!
//! One question per file, so a red name in CI says what broke. This is
//! `agent/tending.rs` driven from outside. Hearing *from* a session is
//! `agent_reporting.rs`; starting one again is `agent_restart.rs`.

mod harness;

use std::time::Duration;

use tokio::time::timeout;

use harness::{
    a_repository, quiet_shell, start, start_in, the_project, worktrees, Client, PATIENCE,
};

#[tokio::test]
async fn a_prompt_lands_in_a_live_session_without_attaching_to_it() {
    // The point of the feature: say something to an agent from the list, with
    // the pane belonging to somebody else. The client here only watches.
    let at = start("agent-prompt").await;
    let mut client = Client::connect(&at.name).await;
    client.attach(at.session).await;

    at.daemon.prompt(at.session, "echo prompt-marker");
    // Once as it arrives, once as the shell prints it. If the bracketed paste
    // leaked through as text, neither happens and this says so.
    client.until_shown("prompt-marker", 2).await;
}

#[tokio::test]
async fn the_settings_file_goes_when_the_session_does() {
    // Nothing we write lives in a file Claude Code owns, and nothing we write
    // outlives the session it was written for.
    let at = start("agent-cleanup").await;
    let path = at.state.join(format!("hooks-{}.json", at.session.0));
    assert!(path.exists(), "{path:?}");

    at.daemon.prompt(at.session, "exit");
    timeout(PATIENCE, async {
        while path.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} is still there", path.display()));
}

#[tokio::test]
async fn a_task_gets_a_checkout_of_its_own_and_gives_it_back() {
    // The whole worktree half, against real git: cut a branch beside the
    // repository, run something in it, and put it away with the session still
    // alive in it — which on Windows is the case that decides whether any of
    // this works, because a live process's working directory cannot be removed.
    let repo = a_repository("cut");
    let at = start_in("agent-worktree", &repo, quiet_shell()).await;
    let project = the_project(&at.daemon);

    let session = at
        .daemon
        .start_agent_with(
            &quiet_shell(),
            project,
            Some("feat/x".into()),
            "do the thing".into(),
        )
        .expect("a task with a checkout of its own");

    let cut = worktrees(&at.daemon);
    assert_eq!(cut.len(), 1, "{cut:?}");
    let (worktree, path, ours) = cut.into_iter().next().expect("the one we cut");
    assert!(ours, "we cut it, so it is ours to remove");
    let path = std::path::PathBuf::from(&path);
    assert!(path.is_dir(), "{path:?}");
    assert!(
        path.starts_with(repo.parent().expect("a parent")),
        "a sibling of the repository, not a child: {path:?}"
    );
    assert!(at.daemon.session(session).is_some(), "running in it");

    at.daemon.reclaim(worktree).expect("put away");
    assert!(!path.exists(), "the checkout is gone: {path:?}");
    assert!(worktrees(&at.daemon).is_empty(), "and so is its row");
    assert!(
        at.daemon.session(session).is_none(),
        "and the session in it"
    );

    // The branch stays, which is what the confirmation promises.
    let branches = std::process::Command::new("git")
        .args(["branch", "--list", "feat/x"])
        .current_dir(&repo)
        .output()
        .expect("git runs");
    assert!(
        String::from_utf8_lossy(&branches.stdout).contains("feat/x"),
        "the branch outlives the checkout"
    );
    // **The daemon goes before the repository does**, because the first
    // session this test started is still sitting in it: on Windows a live
    // process's working directory cannot be removed, so left to the end of
    // scope this would quietly leave a repository behind every run.
    drop(at);
    let _ = std::fs::remove_dir_all(&repo);
    // And the directory the checkout was cut *into*, which reclaiming empties
    // but does not remove — it is the daemon's own layout, beside the
    // repository rather than under it, so nothing else here would ever clear
    // it and every run would leave one behind.
    if let Some(beside) = path.parent() {
        let _ = std::fs::remove_dir_all(beside);
    }
}

#[tokio::test]
async fn a_checkout_we_did_not_cut_is_refused() {
    let repo = a_repository("adopt");
    let at = start_in("agent-adopted", &repo, quiet_shell()).await;
    let project = the_project(&at.daemon);

    // As `adopt_worktrees` records one found on disk at startup.
    let theirs = at.daemon.insert_worktree(|id| {
        wf_core::proto::Entity::Worktree(wf_core::proto::Worktree {
            id,
            project,
            name: "hand-cut".into(),
            path: repo.display().to_string(),
            ours: false,
        })
    });
    let refused = at.daemon.reclaim(theirs).expect_err("not ours");
    assert!(refused.to_string().contains("not ours"), "{refused}");
    assert!(repo.is_dir(), "and nothing was touched");
    drop(at);
    let _ = std::fs::remove_dir_all(&repo);
}
