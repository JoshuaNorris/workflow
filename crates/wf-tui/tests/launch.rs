//! The app starting a daemon for itself — against the real binary, because
//! every part of this that can go wrong is a part a stand-in would not have.
//!
//! One test, and it drives `launch::start` exactly as the link task does: the
//! daemon it finds beside itself, spawned detached, with its output going to a
//! file. Then it connects to the socket that daemon took and asks it to stop,
//! which is the other half of M2.1 and the only tidy way to end this test.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use wf_core::codec;
use wf_core::proto::{Event, Request};
use wf_core::{transport, WIRE_FINGERPRINT};

/// How long a freshly spawned daemon gets to take its socket. Generous: a debug
/// build on a cold file cache is slow, and the cost of being wrong here is a
/// test that fails on a busy machine and nowhere else.
const PATIENCE: Duration = Duration::from_secs(20);

/// The daemon `cargo build` produced, beside the directory this test binary is
/// in (`target/debug/deps/`).
fn built_daemon() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let target = me.parent()?.parent()?;
    let daemon = target.join(if cfg!(windows) {
        "wf-daemon.exe"
    } else {
        "wf-daemon"
    });
    daemon.is_file().then_some(daemon)
}

#[tokio::test]
async fn the_app_starts_a_daemon_for_itself_and_can_stop_it_again() {
    // `cargo test` over the workspace builds it; `cargo test -p wf-tui` alone
    // does not, and a test that lies about what it proved is worse than one
    // that says it did not run.
    let Some(daemon) = built_daemon() else {
        eprintln!("no daemon built beside this test; skipping (run `cargo test` at the root)");
        return;
    };
    let instance = format!("launch-{}", std::process::id());
    let data = std::env::temp_dir().join(format!("wf-launch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::env::set_var("WORKFLOW_INSTANCE", &instance);
    std::env::set_var("WORKFLOW_DATA_DIR", &data);
    std::env::set_var("WORKFLOW_DAEMON", &daemon);

    let address = wf_tui::link::address();
    assert!(
        transport::connect(&address).await.is_err(),
        "nothing is listening on this instance yet"
    );

    let pid = wf_tui::launch::start().expect("a daemon starts");
    assert_ne!(pid, std::process::id());

    // It is a separate process taking a socket, so this is a wait, not a call.
    let deadline = Instant::now() + PATIENCE;
    let mut stream = loop {
        match transport::connect(&address).await {
            Ok(stream) => break stream,
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(e) => panic!("the daemon it started never answered: {e}"),
        }
    };

    codec::write(
        &mut stream,
        &Request::Hello {
            fingerprint: WIRE_FINGERPRINT,
        },
    )
    .await
    .expect("say hello");
    let greeting = codec::read::<_, Event>(&mut stream)
        .await
        .expect("a readable frame")
        .expect("a greeting");
    match greeting {
        Event::Welcome { pid: said } => assert_eq!(said, pid, "and it is the one we started"),
        other => panic!("{other:?}"),
    }

    // What it says goes to a file, so a daemon nobody can see is still a daemon
    // whose complaints can be read.
    let log = wf_core::dirs::log_file();
    assert!(log.is_file(), "{log:?}");

    wf_tui::link::shutdown(&address).await.expect("stop it");
    let deadline = Instant::now() + PATIENCE;
    while transport::connect(&address).await.is_ok() {
        assert!(Instant::now() < deadline, "it never stopped");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = std::fs::remove_dir_all(&data);
}
