//! What a finished session keeps, and what it is let go of (L2 M2.6).
//!
//! The milestone's line is "leave it running overnight with no client — idle
//! sessions are reaped, the daemon is still reachable, memory is flat". These
//! are the three rules that make that true and keep it honest: a live session
//! is never touched, a watched one is never touched, and a finished one nobody
//! has looked at gives back its terminal while keeping its row.

use std::path::Path;
use std::time::Duration;

use tokio::time::timeout;

use wf_daemon::session::{Spawn, Watching};
use wf_daemon::Daemon;

const PATIENCE: Duration = Duration::from_secs(20);
/// Everything here is about sessions that have been alone for "long enough",
/// and a test cannot wait for the real half-hour.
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
    }
}

#[tokio::test]
async fn a_finished_session_nobody_is_watching_gives_its_terminal_back() {
    let cwd = std::env::current_dir().expect("a working directory");
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    let id = daemon
        .start_session(project, "brief", &brief(&cwd))
        .expect("spawn");
    let session = daemon.session(id).expect("the session");

    timeout(PATIENCE, async {
        while session.exit().is_none() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("it ends on its own");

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
    daemon.shutdown();
}
