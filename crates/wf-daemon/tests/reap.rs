//! What a finished session keeps, and what it is let go of (L2 M2.6).
//!
//! The milestone's line is "leave it running overnight with no client — idle
//! sessions are reaped, the daemon is still reachable, memory is flat". These
//! are the rules that make that true and keep it honest: a live session is
//! never touched, a watched one is never touched, a finished one nobody has
//! looked at gives back its terminal while keeping its row, and the clock that
//! decides "has looked at" starts when the last reader leaves rather than when
//! the session ended.
//!
//! The last test drives the sweep itself, on its own timer, rather than
//! calling the thing the sweep calls.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::timeout;

use wf_daemon::session::{Spawn, Watching};
use wf_daemon::{reap, Daemon};

const PATIENCE: Duration = Duration::from_secs(20);
/// Most of this is about sessions that have been alone for "long enough", and
/// a test cannot wait for the real half-hour.
const AT_ONCE: Duration = Duration::from_millis(0);

/// Something that ends by itself, straight away.
fn brief(cwd: &Path) -> Spawn {
    let (program, args) = if cfg!(windows) {
        ("cmd.exe", vec!["/c".to_string(), "echo done".to_string()])
    } else {
        ("/bin/sh", vec!["-c".to_string(), "echo done".to_string()])
    };
    Spawn {
        program: program.into(),
        args,
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
        env_remove: Vec::new(),
    }
}

/// Something that sits there until it is stopped.
fn lasting(cwd: &Path) -> Spawn {
    let (program, args) = if cfg!(windows) {
        (
            "powershell.exe",
            vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-Command".to_string(),
                "Start-Sleep 300".to_string(),
            ],
        )
    } else {
        ("/bin/sh", vec!["-c".to_string(), "sleep 300".to_string()])
    };
    Spawn {
        program: program.into(),
        args,
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
        env_remove: Vec::new(),
    }
}

/// A daemon holding one session that has already ended.
async fn finished(what: &str) -> (Arc<Daemon>, wf_core::proto::EntityId) {
    let cwd = std::env::current_dir().expect("a working directory");
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    let id = daemon
        .start_session(project, what, &brief(&cwd))
        .expect("spawn");
    let session = daemon.session(id).expect("the session");
    timeout(PATIENCE, async {
        while session.exit().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("it ends on its own");
    (daemon, id)
}

#[tokio::test]
async fn a_finished_session_nobody_is_watching_gives_its_terminal_back() {
    let (daemon, id) = finished("brief").await;
    let session = daemon.session(id).expect("the session");

    // Watched, it is left alone however long it has been finished.
    let watching = Watching::on(daemon.session(id).expect("the session"));
    assert!(daemon.let_go_of_idle(AT_ONCE).is_empty());
    assert!(session.holding(), "somebody is reading it");
    drop(watching);

    assert_eq!(daemon.let_go_of_idle(AT_ONCE), vec![id]);
    assert!(!session.holding(), "the terminal is given back");
    // Twice is not twice: there is nothing left to let go of.
    assert!(daemon.let_go_of_idle(AT_ONCE).is_empty());

    // The row is still there, and still says what became of it — which is what
    // makes this letting go rather than forgetting.
    assert!(daemon
        .session(id)
        .is_some_and(|s| s.exit() == Some(Some(0))));

    // And it can still be attached to: an empty screen at the size asked for,
    // rather than an error nobody can act on.
    session.resize(80, 24);
    let grid = session.grid();
    assert_eq!((grid.cols, grid.rows), (80, 24));
    assert!(
        grid.lines
            .iter()
            .all(|line| line.0.iter().all(|cell| cell.0 == ' ')),
        "an empty screen, not the one it had"
    );
}

#[tokio::test]
async fn the_clock_starts_when_the_last_reader_leaves() {
    let (daemon, id) = finished("watched").await;
    let session = daemon.session(id).expect("the session");

    // It ended a moment ago, so by any clock it is already idle…
    let idle = Duration::from_millis(300);
    tokio::time::sleep(idle).await;
    assert_eq!(
        daemon.let_go_of_idle(idle),
        vec![id],
        "unwatched, it is past the idle time"
    );

    // …but reading it starts the clock again when the reader leaves.
    let (daemon, id) = finished("watched-again").await;
    let session_again = daemon.session(id).expect("the session");
    let watching = Watching::on(Arc::clone(&session_again));
    tokio::time::sleep(idle).await;
    drop(watching);
    assert!(
        daemon.let_go_of_idle(idle).is_empty(),
        "the reader only just left"
    );
    assert!(session_again.holding());
    tokio::time::sleep(idle * 2).await;
    assert_eq!(daemon.let_go_of_idle(idle), vec![id], "and now it is idle");

    drop(session);
}

#[tokio::test]
async fn a_session_that_is_still_running_is_never_let_go() {
    let cwd = std::env::current_dir().expect("a working directory");
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    let id = daemon
        .start_session(project, "lasting", &lasting(&cwd))
        .expect("spawn");

    // Nobody is watching it and it has been alone since it started, which is
    // every condition but the one that matters.
    assert!(daemon.let_go_of_idle(AT_ONCE).is_empty());
    assert!(
        daemon.session(id).is_some_and(|s| s.holding()),
        "an agent working unattended is the normal case, not a leak"
    );
    let stopping = Arc::clone(&daemon);
    tokio::task::spawn_blocking(move || stopping.shutdown())
        .await
        .expect("shutdown finishes");
}

/// The sweep on its own timer, which is what actually runs in a daemon.
#[tokio::test]
async fn the_sweep_comes_round_by_itself() {
    // Both knobs, read by the code under test rather than passed to it.
    std::env::set_var("WORKFLOW_IDLE_SECS", "1");
    assert_eq!(reap::after(), Duration::from_secs(1));
    assert_eq!(
        reap::every(),
        Duration::from_secs(1),
        "a quarter of the idle time, floored at a second"
    );

    let (daemon, id) = finished("swept").await;
    let session = daemon.session(id).expect("the session");
    let sweeping = Arc::clone(&daemon);
    let task = tokio::spawn(reap::reap(sweeping));

    timeout(PATIENCE, async {
        while session.holding() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the sweep comes round and lets go of it");
    task.abort();
}
