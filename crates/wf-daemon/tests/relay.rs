//! `wf-daemon relay` as the app on another machine meets it: a child process
//! whose stdin and stdout are a connection to the daemon serving here.
//!
//! The real binary, because the thing under test is the process — its stdio,
//! its exit, what it says on stderr — and not the function inside it.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::oneshot;
use tokio::time::timeout;

use wf_core::codec;
use wf_core::proto::{Entity, Event, Request};
use wf_core::transport;
use wf_core::WIRE_FINGERPRINT;
use wf_daemon::{run, Daemon};

const PATIENCE: Duration = Duration::from_secs(20);

fn relay(instance: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wf-daemon"));
    cmd.arg("relay")
        .env("WORKFLOW_INSTANCE", instance)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

#[tokio::test]
async fn the_relay_is_a_connection_to_the_daemon_on_stdin_and_stdout() {
    let instance = format!("relay-e2e-{}", std::process::id());
    let listener = transport::bind(&transport::address(&instance)).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let cwd = std::env::current_dir().unwrap();
    daemon.add_project(&cwd).expect("a project");
    let (stop, stopped) = oneshot::channel::<()>();
    let served = tokio::spawn(run(listener, daemon, async {
        let _ = stopped.await;
    }));

    let mut child = relay(&instance).spawn().expect("the relay starts");
    let mut to = child.stdin.take().unwrap();
    let mut from = child.stdout.take().unwrap();

    codec::write(
        &mut to,
        &Request::Hello {
            fingerprint: WIRE_FINGERPRINT,
        },
    )
    .await
    .unwrap();
    let hello = timeout(PATIENCE, codec::read::<_, Event>(&mut from))
        .await
        .expect("an answer in time")
        .unwrap();
    assert!(matches!(hello, Some(Event::Welcome { .. })), "{hello:?}");

    codec::write(&mut to, &Request::Subscribe).await.unwrap();
    let snapshot = timeout(PATIENCE, codec::read::<_, Event>(&mut from))
        .await
        .expect("a snapshot in time")
        .unwrap();
    let Some(Event::Snapshot { entities }) = snapshot else {
        panic!("expected a snapshot, got {snapshot:?}");
    };
    assert!(
        entities.iter().any(|e| matches!(e, Entity::Project(_))),
        "{entities:?}"
    );

    // The client going away is the end of the relay, and a clean one.
    drop(to);
    let status = timeout(PATIENCE, child.wait())
        .await
        .expect("the relay ends when its client does")
        .unwrap();
    assert!(status.success(), "{status:?}");

    let _ = stop.send(());
    let _ = served.await;
}

/// The daemon going away is the end of the relay too, while its client is
/// still there and saying nothing — which is how the client hears it.
#[tokio::test]
async fn the_relay_ends_when_the_daemon_does() {
    let instance = format!("relay-gone-{}", std::process::id());
    let listener = transport::bind(&transport::address(&instance)).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let (stop, stopped) = oneshot::channel::<()>();
    let served = tokio::spawn(run(listener, daemon, async {
        let _ = stopped.await;
    }));

    let mut child = relay(&instance).spawn().expect("the relay starts");
    // Held open and silent for the whole test.
    let mut to = child.stdin.take().unwrap();
    let mut from = child.stdout.take().unwrap();
    codec::write(
        &mut to,
        &Request::Hello {
            fingerprint: WIRE_FINGERPRINT,
        },
    )
    .await
    .unwrap();
    let hello = timeout(PATIENCE, codec::read::<_, Event>(&mut from))
        .await
        .expect("an answer in time")
        .unwrap();
    assert!(matches!(hello, Some(Event::Welcome { .. })), "{hello:?}");

    let _ = stop.send(());
    let _ = served.await;
    let status = timeout(PATIENCE, child.wait())
        .await
        .expect("the relay ends with its daemon, though its client is still there")
        .unwrap();
    assert!(status.success(), "{status:?}");
    drop(to);
}

#[tokio::test]
async fn with_no_daemon_the_relay_says_so_on_stderr_and_fails() {
    let instance = format!("relay-nobody-{}", std::process::id());
    let mut child = relay(&instance).spawn().expect("the relay starts");
    let mut said = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .await
        .unwrap();
    let status = timeout(PATIENCE, child.wait()).await.unwrap().unwrap();
    assert!(!status.success());
    assert!(said.contains("not running"), "{said}");
}
