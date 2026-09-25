//! The app starting a daemon for itself — against the real binary, because
//! every part of this that can go wrong is a part a stand-in would not have.
//!
//! One test, and it drives `launch::start` exactly as the link task does: the
//! daemon it finds beside itself, spawned detached, with its output going to a
//! file. Then it connects to the socket that daemon took and asks it to stop,
//! which is the other half of M2.1 and the only tidy way to end this test.
//!
//! **Three things here are about the test surviving its own failure** (T23),
//! because the way this used to fail cost twenty minutes and three processes
//! killed by hand:
//!
//! * It **builds** the daemon rather than hoping one was built. `cargo test -p
//!   wf-tui` does not build another package's binary, so the one beside this
//!   test was whatever was last built — and after an edit to a wire type that
//!   is a daemon this app cannot speak to.
//! * It **kills what it started, on every path out**, panic included. A daemon
//!   left running is worse than the failure that left it: on Windows a running
//!   executable cannot be relinked, so the *next* build blocks in the linker
//!   with no output at all.
//! * It **refuses to run when something is already listening** on the one
//!   address it uses, and says so, rather than talking to a daemon it did not
//!   start.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use wf_core::codec;
use wf_core::proto::{Event, Request};
use wf_core::{transport, WIRE_FINGERPRINT};

/// How long a freshly spawned daemon gets to take its socket. Generous: a debug
/// build on a cold file cache is slow, and the cost of being wrong here is a
/// test that fails on a busy machine and nowhere else.
const PATIENCE: Duration = Duration::from_secs(20);

/// The instance this test's daemon lives on. Fixed, not keyed to the process,
/// which is what makes an orphan from a previous run *findable*: nothing else
/// ever listens here, so anything that does is a leak, and the test can say so
/// instead of quietly starting a second one beside it.
const INSTANCE: &str = "wf-tui-launch-test";

/// The daemon this test runs against, built now rather than found.
///
/// There is no `CARGO_BIN_EXE_wf-daemon` to ask for — cargo sets that only for
/// binaries of the *same* package — so the build is asked for directly, with
/// the cargo that is running this test and into the profile this test binary
/// itself came out of. The binary then lands beside the `deps/` directory the
/// test is in, which is where `launch::program` looks anyway.
fn build_daemon() -> PathBuf {
    let dir = profile_dir();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "-p", "wf-daemon", "--profile", &profile_of(&dir)])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("cargo can be run from a test cargo itself started");
    assert!(
        status.success(),
        "`cargo build -p wf-daemon` failed; this test cannot run without it"
    );
    let daemon = dir.join(if cfg!(windows) {
        "wf-daemon.exe"
    } else {
        "wf-daemon"
    });
    assert!(
        daemon.is_file(),
        "the daemon was built but is not at {} — a cross-compiled run (`--target`) \
         puts it somewhere this does not look",
        daemon.display()
    );
    daemon
}

/// `target/<profile>/`, from `target/<profile>/deps/<this test>`.
fn profile_dir() -> PathBuf {
    let me = std::env::current_exe().expect("a test binary has a path");
    me.parent()
        .and_then(Path::parent)
        .expect("a test binary lives in target/<profile>/deps/")
        .to_path_buf()
}

/// The `--profile` name for a build directory. `dev` is the one profile whose
/// directory is not called after it; every other profile's is.
fn profile_of(dir: &Path) -> String {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    if name == "debug" {
        "dev".to_string()
    } else {
        name.into_owned()
    }
}

/// A daemon this test started, ended whatever happens — including on the panic
/// of an assertion further down. Nothing here may leak a process (T23).
struct Started(Option<u32>);

impl Started {
    /// Stopped the polite way already; there is nothing left to kill, and the
    /// pid may by now belong to somebody else.
    fn stopped(&mut self) {
        self.0 = None;
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let Some(pid) = self.0 else { return };
        let pid = pid.to_string();
        // `/T` and `-9`: the daemon starts a shell, and what we are avoiding is
        // anything at all still holding the binary open.
        let killed = if cfg!(windows) {
            Command::new("taskkill")
                .args(["/PID", &pid, "/T", "/F"])
                .output()
        } else {
            Command::new("kill").args(["-9", &pid]).output()
        };
        if killed.is_err() {
            eprintln!("could not end the daemon at pid {pid}; end it by hand");
        }
    }
}

/// Refuse to run against a daemon this test did not start.
///
/// The address is this test's alone, so anything listening on it is an orphan
/// from an earlier run — and on Windows that same orphan is what will block the
/// next link of `wf-daemon.exe` with no output at all, which is the twenty
/// minutes this is here to turn into a sentence.
async fn nothing_is_listening(address: &str) {
    if transport::connect(address).await.is_err() {
        return;
    }
    let by_hand = if cfg!(windows) {
        "taskkill /IM wf-daemon.exe /F"
    } else {
        "pkill -f wf-daemon"
    };
    panic!(
        "a daemon is already listening on {address}, and this test did not start it.\n\
         Only this test ever uses that address, so it is left over from a run that \
         failed before its shutdown.\n\
         End it with `{by_hand}` and run again — on Windows it will otherwise block \
         the next link of wf-daemon.exe with no output at all.\n\
         Its log, which names its pid, is at {}.",
        wf_core::dirs::log_file().display()
    );
}

#[tokio::test]
async fn the_app_starts_a_daemon_for_itself_and_can_stop_it_again() {
    let data = std::env::temp_dir().join(format!("wf-{INSTANCE}"));
    std::env::set_var("WORKFLOW_INSTANCE", INSTANCE);
    std::env::set_var("WORKFLOW_DATA_DIR", &data);

    let address = wf_tui::link::address();
    // Before the build, not after: a leftover daemon is exactly what stops the
    // build finishing, and an error beats a linker that says nothing.
    nothing_is_listening(&address).await;
    let _ = std::fs::remove_dir_all(&data);

    std::env::set_var("WORKFLOW_DAEMON", build_daemon());

    let pid = wf_tui::launch::start().expect("a daemon starts");
    let mut started = Started(Some(pid));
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
        // The fingerprint is the one thing a stale binary gets wrong, and the
        // build above is what stops that happening; if it ever does, say which.
        other => panic!("the daemon would not have us: {other:?}"),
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
    started.stopped();
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
fn a_build_directory_names_its_profile_except_for_dev() {
    // `--profile debug` is not a thing cargo accepts, and a release run that
    // built the daemon into `debug/` would test the wrong binary.
    assert_eq!(profile_of(Path::new("/w/target/debug")), "dev");
    assert_eq!(profile_of(Path::new("/w/target/release")), "release");
    assert_eq!(profile_of(Path::new("/w/target/bench-ish")), "bench-ish");
}
