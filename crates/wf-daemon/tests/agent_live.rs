//! **The real thing.** The two tests that launch Claude Code itself, talk to
//! the network and spend tokens — ignored by default, run deliberately.
//!
//! They are in a file of their own for two reasons. One is cost: nothing here
//! runs in CI or in an ordinary `cargo test`, and keeping them apart makes
//! that visible rather than a pair of attributes buried in a long file. The
//! other is that they build their daemon by hand instead of through the
//! harness — the pieces have to go up in a different order, and one of them
//! deliberately leaves the status machine out of the loop — so they share the
//! shape of the harness without sharing its setup.
//!
//! Both end what they started ([`harness::Ending`]), which matters more here
//! than anywhere: a leaked Claude Code goes on holding a conversation, a
//! worktree and a network connection.
//!
//! ```text
//! cargo test -p wf-daemon --test agent_live -- --ignored --nocapture
//! ```

mod harness;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;

use wf_agent::hooks::HookServer;
use wf_core::status;
use wf_core::transport;
use wf_daemon::{agents, run, Daemon};

use harness::{pane, Client, Ending};

/// Everything above proves the chain with a shell standing in for an agent.
/// This one launches Claude Code itself, in a directory of its own, with a
/// prompt that asks for a word back — and watches the row go yellow and then
/// green without anything in the test knowing a hook from a PTY.
///
/// **It launches the CLI in its non-interactive mode**, and that is a deliberate
/// limit on what it proves. Interactively, a directory the CLI has not seen
/// before opens with a trust prompt that only a person can answer — four live
/// runs went into establishing that a test cannot answer it reliably, and the
/// last of them left the dialog on screen with the session alive and silent
/// behind it. So this proves the hook channel, the status machine and the wire
/// against the real CLI; what it does not prove is the interactive first
/// launch, which a person meets in the pane anyway.
///
/// Ignored by default: it needs the CLI installed and logged in, it talks to the
/// network, and it spends tokens.
#[tokio::test]
#[ignore = "launches a real agent: needs Claude Code, the network, and tokens"]
async fn a_real_agent_reports_for_itself() {
    let patience = Duration::from_secs(180);
    let name = transport::address(&format!("agent-real-{}", std::process::id()));
    let listener = transport::bind(&name).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let state = std::env::temp_dir().join(format!("workflow-real-{}", std::process::id()));
    daemon.with_state_dir(state.clone());
    let _ending = Ending {
        daemon: Arc::clone(&daemon),
        state,
    };

    let (server, hooks, hook_listener) = HookServer::bind().await.expect("a loopback port");
    daemon.with_hooks(Arc::clone(&server));
    tokio::spawn(server.run(hook_listener));
    tokio::spawn(agents(Arc::clone(&daemon), hooks));

    // Somewhere harmless: agents here run unattended, so they are not pointed
    // at a repository by a test.
    let cwd = std::env::temp_dir().join(format!("workflow-real-work-{}", std::process::id()));
    std::fs::create_dir_all(&cwd).expect("a working directory");
    let project = daemon.add_project(&cwd).expect("a project");
    // Claude Code, as the app launches it, plus `-p`. Its own `--help` says the
    // workspace trust dialog is skipped when it is not interactive, and the
    // spike showed hooks fire in this mode exactly as they do in the other.
    let headless = wf_agent::harness::Harness {
        extra_args: &["-p"],
        ..wf_agent::harness::CLAUDE_CODE
    };
    let session = daemon
        .start_agent_with(
            &headless,
            project,
            None,
            "Reply with the single word READY.".into(),
        )
        .expect("claude launches");

    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(run(listener, Arc::clone(&daemon), async {
        let _ = stopped.await;
    }));
    let mut client = Client::connect(&name).await;
    client.attach(session).await;

    // Yellow while it works, green when it finishes — from hooks the CLI sent
    // to a port it was told about in a file we wrote, through a status machine
    // that has never heard of Claude Code, onto a row over the wire.
    client
        .until_status_within(session, status::RUNNING, patience)
        .await;
    client
        .until_status_within(session, status::FINISHED_UNREAD, patience)
        .await;
    println!("the pane held:\n{}", client.text().trim_end());
    drop(stop);
}

/// **Nothing reports a cancelled turn.** (T18, from T11. Run 2026-09-24.)
///
/// T11 disproved half of M4.5's premise: Claude Code sends no `OSC 9;4`, so the
/// emulator route to cancel detection is empty. The other half — that no hook
/// fires when a person presses Esc — was inherited from nebula and had never
/// been tested here. It holds. A turn forty numbers deep, interrupted, with the
/// pane showing `Interrupted - What should Claude do instead?`, produced **no
/// hook at all** in the forty-five seconds after. So both routes are empty and
/// T18 is a real decision rather than a missing line of code.
///
/// This stays as a test rather than a note because the day it starts failing is
/// the day T18 answers itself for free.
///
/// It launches the CLI **interactively**, which the other live test cannot: a
/// directory the CLI has not seen before opens with a trust prompt only a
/// person can answer. So it runs in this repository, which is already trusted
/// on a machine that has used the CLI here — and that is a real limit on where
/// this test can run at all.
///
/// The prompt asks for something long and toolless, the Esc goes in while it is
/// still going, and every hook that arrives is printed with the moment it
/// arrived. `agents` is deliberately not running: the events are read raw
/// rather than after the status machine has had its way with them.
///
/// It launches exactly the way the app does. The first run of it could not:
/// the app launched with `bypassPermissions` then, and the CLI answers that
/// with a full-screen warning that blocks everything until a person accepts
/// it — which is how T3 was found. Agents are launched with `acceptEdits` now,
/// so there is no warning to get past and nothing here has to work around one.
///
/// Ignored by default: it needs the CLI installed and logged in, it talks to
/// the network, and it spends tokens.
#[tokio::test]
#[ignore = "launches a real agent interactively: needs Claude Code, the network, and tokens"]
async fn what_a_cancelled_turn_reports() {
    let working = Duration::from_secs(60);
    let after_escape = Duration::from_secs(45);

    let daemon: Arc<Daemon> = Daemon::new();
    let state = std::env::temp_dir().join(format!("workflow-cancel-{}", std::process::id()));
    daemon.with_state_dir(state.clone());
    let _ending = Ending {
        daemon: Arc::clone(&daemon),
        state,
    };
    let (server, mut hooks, hook_listener) = HookServer::bind().await.expect("a loopback port");
    daemon.with_hooks(Arc::clone(&server));
    tokio::spawn(server.run(hook_listener));

    // This repository: the one directory on this machine the CLI is certain to
    // trust, which is what makes an interactive launch possible at all.
    let cwd = std::env::current_dir()
        .expect("a working directory")
        .parent()
        .expect("crates/")
        .parent()
        .expect("the repository")
        .to_path_buf();
    let project = daemon.add_project(&cwd).expect("a project");
    let session = daemon
        .start_agent_with(
            &wf_agent::harness::CLAUDE_CODE,
            project,
            None,
            "Count slowly from 1 to 200, one number per line, with a sentence \
             of your own between each. Use no tools."
                .into(),
        )
        .expect("claude launches");

    let started = std::time::Instant::now();
    let mut seen: Vec<(Duration, String)> = Vec::new();

    // Wait for the turn to be under way, then interrupt it.
    let first = timeout(working, hooks.recv()).await;
    if let Ok(Some((_, event))) = first {
        seen.push((started.elapsed(), format!("{event:?}")));
    }
    tokio::time::sleep(Duration::from_secs(12)).await;
    let live = daemon.session(session).expect("the session");
    println!("--- the pane, just before Esc ---\n{}", pane(&live));
    live.write(b"\x1b");
    let escaped = started.elapsed();
    println!("--- Esc written at {escaped:?} ---");

    // Everything that arrives afterwards, for long enough that a slow report
    // would still be caught.
    let deadline = tokio::time::Instant::now() + after_escape;
    loop {
        match timeout(Duration::from_millis(500), hooks.recv()).await {
            Ok(Some((_, event))) => seen.push((started.elapsed(), format!("{event:?}"))),
            Ok(None) => break,
            Err(_) if tokio::time::Instant::now() >= deadline => break,
            Err(_) => {}
        }
    }

    println!("--- the pane, after Esc ---\n{}", pane(&live));
    println!("--- every hook, and when ---");
    for (at, event) in &seen {
        let mark = if *at > escaped { "after " } else { "before" };
        println!("  {mark} {:>6}ms  {event}", at.as_millis());
    }
    let after: Vec<&String> = seen
        .iter()
        .filter(|(at, _)| *at > escaped)
        .map(|(_, event)| event)
        .collect();
    println!("--- {} hook(s) after Esc: {after:?} ---", after.len());

    // The turn really was running, or this measures nothing.
    assert!(
        seen.iter().any(|(_, event)| event.starts_with("Prompt")),
        "the turn never started, so the Esc cancelled nothing"
    );
    assert!(
        after.is_empty(),
        "something now reports a cancelled turn: {after:?}. That is good news \
         — T18 may be answerable with this instead of a timeout or a scrape. \
         Read what arrived and update the status machine."
    );
}
