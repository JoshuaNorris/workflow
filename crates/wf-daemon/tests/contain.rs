//! Ending a session ends everything it started (L1 M1.2, D6).
//!
//! The demonstration the milestone asked for, as a test rather than as an
//! afternoon: spawn a child that spawns a grandchild which outlives it, end the
//! session, and watch the grandchild go. It is the same shape on both
//! platforms and it is the whole reason a session is held in a job object on
//! Windows and a process group on unix.
//!
//! The grandchild is deliberately one that survives the polite path — it
//! ignores the interrupt, the way a backgrounded process is entitled to — so
//! what this proves is the hold and not the courtesy.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::time::timeout;

use wf_daemon::contain::alive;
use wf_daemon::session::Spawn;
use wf_daemon::Daemon;

const PATIENCE: Duration = Duration::from_secs(30);

/// A file of this test's own, gone before it starts and after it ends.
fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("workflow-{name}-{}.pid", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// Run something that starts a grandchild, write the grandchild's process id
/// to `pidfile`, and then sit there.
fn starts_a_grandchild(cwd: &Path, pidfile: &Path) -> Spawn {
    let pid = pidfile.display().to_string();
    let (program, args) = if cfg!(windows) {
        // `Start-Process` is a launch of its own rather than a pipeline child,
        // so the grandchild is not tied to this shell's lifetime and does not
        // die with it — which is exactly the leak the job object is for.
        let script = format!(
            "$p = Start-Process -PassThru -WindowStyle Hidden powershell \
             -ArgumentList '-NoProfile','-Command','Start-Sleep 300'; \
             Set-Content -Path '{pid}' -Value $p.Id; Start-Sleep 300"
        );
        (
            "powershell.exe".to_string(),
            vec![
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-Command".to_string(),
                script,
            ],
        )
    } else {
        // Asynchronous, so the shell sets the child's interrupt to ignored —
        // and `exec` keeps that disposition on the program that replaces it.
        let script = format!("sh -c 'echo $$ > {pid}; exec sleep 300' & sleep 300");
        ("/bin/sh".to_string(), vec!["-c".to_string(), script])
    };
    Spawn {
        program: program.into(),
        args,
        cwd: cwd.to_path_buf(),
        env: Vec::new(),
    }
}

/// The pid the grandchild wrote down, once it has written it.
async fn grandchild(pidfile: &Path) -> u32 {
    timeout(PATIENCE, async {
        loop {
            if let Ok(text) = std::fs::read_to_string(pidfile) {
                // Windows writes it as UTF-16 or with a trailing newline
                // depending on the shell; either way the digits are the answer.
                let digits: String = text.chars().filter(char::is_ascii_digit).collect();
                if let Ok(pid) = digits.parse::<u32>() {
                    return pid;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no grandchild pid in {}", pidfile.display()))
}

async fn until_gone(pid: u32) {
    timeout(PATIENCE, async {
        while alive(pid) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{pid} is still running"));
}

#[tokio::test]
async fn ending_a_session_ends_what_its_child_started() {
    let cwd = std::env::current_dir().expect("a working directory");
    let pidfile = scratch("grandchild");
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    let session = daemon
        .start_session(project, "nested", &starts_a_grandchild(&cwd, &pidfile))
        .expect("spawn");

    let grandchild = grandchild(&pidfile).await;
    assert!(alive(grandchild), "the grandchild is running to begin with");

    let held = daemon.session(session).expect("the session");
    tokio::task::spawn_blocking(move || held.stop())
        .await
        .expect("stopping finishes");
    until_gone(grandchild).await;

    // And a session we ended reports no exit code, rather than whatever number
    // the platform attaches to a process it was told to terminate.
    let ended = daemon.session(session).expect("the row's session");
    let code = timeout(PATIENCE, async {
        loop {
            if let Some(code) = ended.exit() {
                return code;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the exit is recorded");
    assert_eq!(code, None, "we ended it; there is no code to report");
    let _ = std::fs::remove_file(&pidfile);
}

/// The same guarantee from the other end: the daemon going away takes every
/// session's whole process tree with it, not just the children it spawned.
#[tokio::test]
async fn a_daemon_stopping_leaves_no_grandchildren_behind() {
    let cwd = std::env::current_dir().expect("a working directory");
    let pidfile = scratch("orphan");
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd).expect("a project");
    daemon
        .start_session(project, "nested", &starts_a_grandchild(&cwd, &pidfile))
        .expect("spawn");

    let grandchild = grandchild(&pidfile).await;
    assert!(alive(grandchild), "the grandchild is running to begin with");

    let stopping = daemon.clone();
    tokio::task::spawn_blocking(move || stopping.shutdown())
        .await
        .expect("shutdown finishes");
    until_gone(grandchild).await;
    let _ = std::fs::remove_file(&pidfile);
}
