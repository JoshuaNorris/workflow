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
//! * It **builds** the daemon rather than hoping one was built, and uses the
//!   path cargo says it built it at. `cargo test -p wf-tui` does not build
//!   another package's binary, so the one beside this test was whatever was
//!   last built — and after an edit to a wire type that is a daemon this app
//!   cannot speak to.
//! * It **kills what it started, on every path out**, panic included, and only
//!   while that pid is still the daemon. A daemon left running is worse than
//!   the failure that left it: on Windows a running executable cannot be
//!   relinked, so the *next* build blocks in the linker with no output at all.
//! * It **refuses to run when something is already listening** on the one
//!   address it uses — an address belonging to this checkout alone — and says
//!   which process to end, rather than talking to a daemon it did not start.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wf_core::codec;
use wf_core::proto::{Event, Request};
use wf_core::{transport, WIRE_FINGERPRINT};

/// How long a freshly spawned daemon gets to take its socket. Generous: a debug
/// build on a cold file cache is slow, and the cost of being wrong here is a
/// test that fails on a busy machine and nowhere else.
const PATIENCE: Duration = Duration::from_secs(20);

/// The file name of the daemon on this platform.
const DAEMON: &str = if cfg!(windows) {
    "wf-daemon.exe"
} else {
    "wf-daemon"
};

/// The instance this test's daemon lives on: **fixed per checkout**.
///
/// Fixed, because that is what makes an orphan *findable* — an address keyed to
/// the process can never collide, which is precisely why the orphan used to be
/// invisible, so the refusal below would never fire.
///
/// Per checkout, because a pipe name and `%TEMP%` are machine-wide while this
/// repo is worked in several worktrees at once. With one shared name, two
/// checkouts running this test together both passed the refusal, both spawned,
/// and the loser of the race for the pipe exited at once — its test then died
/// on the greeting, and its cleanup deleted the data directory out from under
/// the winner's running daemon.
fn instance() -> String {
    instance_for(env!("CARGO_MANIFEST_DIR"))
}

/// The same, from a path handed in, so the one property that matters — two
/// checkouts, two names — can be asserted without two checkouts.
fn instance_for(path: &str) -> String {
    // FNV-1a: the same fixed, dependency-free hash the wire fingerprint uses.
    // It only has to differ between checkouts.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("wf-tui-launch-{hash:016x}")
}

/// The daemon this test runs against, built now rather than found.
///
/// There is no `CARGO_BIN_EXE_wf-daemon` to ask for — cargo sets that only for
/// binaries of the *same* package — so the build is asked for directly, with
/// the cargo that is running this test and in the profile this test binary
/// itself came out of.
///
/// **Cargo is asked where it put it, rather than guessed at.** A guessed path
/// is how a stale binary gets used, and a stale binary is the whole of T23: a
/// cross-compiled run (`--target`) builds for the host and leaves the binary
/// somewhere else entirely, so guessing would pick up whatever cross-built
/// leftovers happened to be sitting in this directory and quietly test those.
fn build_daemon() -> PathBuf {
    let dir = profile_dir();
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "build",
            "-p",
            "wf-daemon",
            "--profile",
            &profile_of(&dir),
            "--message-format=json-render-diagnostics",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("cargo can be run from a test cargo itself started");
    assert!(
        out.status.success(),
        "`cargo build -p wf-daemon` failed; this test cannot run without it:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let daemon = built_executable(&String::from_utf8_lossy(&out.stdout), DAEMON)
        .expect("cargo says where it put the binary it just built");
    assert!(
        daemon.starts_with(&dir),
        "cargo built the daemon at {}, but this test runs out of {}.\n\
         That is a cross-compiled run (`--target`): the daemon was built for the \
         host, and anything sitting in this directory is exactly the stale binary \
         T23 exists to stop being used.",
        daemon.display(),
        dir.display()
    );
    daemon
}

/// The last executable named `name` in cargo's JSON messages.
///
/// Scanned by hand rather than parsed: it is one string with one escape rule to
/// honour — a Windows path is mostly backslashes — and taking on a JSON parser
/// for it would be the larger thing to justify. `name` is checked because build
/// scripts are artifacts with executables too.
fn built_executable(messages: &str, name: &str) -> Option<PathBuf> {
    messages
        .split("\"executable\":\"")
        .skip(1)
        .filter_map(json_string)
        .map(PathBuf::from)
        .filter(|path| path.file_name().is_some_and(|f| f == name))
        .last()
}

/// A JSON string body, from just after its opening quote to just before its
/// closing one, with its escapes undone.
fn json_string(from: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = from.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            _ => out.push(c),
        }
    }
    None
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
struct Started {
    /// `None` once it has been stopped politely, or once it is known to have
    /// gone on its own.
    pid: Option<u32>,
}

impl Started {
    /// Stopped the polite way already; there is nothing left to kill.
    fn stopped(&mut self) {
        self.pid = None;
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let Some(pid) = self.pid else { return };
        if !end(pid) {
            eprintln!("could not end the daemon at pid {pid}; end it by hand");
        }
    }
}

/// End the daemon at `pid` — **and only while that pid is still the daemon.**
///
/// `launch::start` drops the child handle as soon as it has spawned, so the pid
/// is free for reuse the moment the daemon exits. The path that matters is not
/// the tidy one: it is a daemon that exited on its own — the loser of a race
/// for the pipe is dead inside 50ms — and a failure seconds later that brings
/// us here to kill a pid somebody else now owns.
///
/// `/T` and `-9` because the daemon starts a shell of its own, and what this is
/// avoiding is anything at all still holding the binary open. That is also what
/// makes killing the wrong tree expensive enough to check first.
#[cfg(windows)]
fn end(pid: u32) -> bool {
    // `taskkill` takes the image-name filter alongside `/PID` and quietly kills
    // nothing when it does not match. Watched: it says "No tasks running with
    // the specified criteria" and leaves the process alone.
    Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F", "/FI"])
        .arg(format!("IMAGENAME eq {DAEMON}"))
        .output()
        .is_ok()
}

#[cfg(unix)]
fn end(pid: u32) -> bool {
    let pid = pid.to_string();
    // `ps -o comm=` is the same question the image-name filter asks on Windows.
    let still_the_daemon = Command::new("ps")
        .args(["-o", "comm=", "-p", &pid])
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim()
                .ends_with(DAEMON)
        });
    // A pid that is gone, or now somebody else's, is left alone and is not a
    // failure: there is nothing of ours left to end.
    !still_the_daemon || Command::new("kill").args(["-9", &pid]).output().is_ok()
}

/// Refuse to run against a daemon on this test's own address.
///
/// Narrowly: **this checks the address, and the hazard is the file.** Any
/// `wf-daemon.exe` running from this checkout holds the binary open — one
/// behind a live session of the app included — and that one listens elsewhere,
/// sails through here, and then hangs [`build_daemon`] in the linker with
/// nothing to say. What this does catch is the failure T23 is about: a daemon
/// on the one address this test uses, which is either a second copy of the test
/// running now or an orphan of one that died before its shutdown.
async fn nothing_is_listening(address: &str) {
    if transport::connect(address).await.is_err() {
        return;
    }
    let log = wf_core::dirs::log_file();
    let named = match pid_in_log(&log) {
        Some(pid) if cfg!(windows) => format!("Its log says pid {pid}: `taskkill /PID {pid} /F`."),
        Some(pid) => format!("Its log says pid {pid}: `kill -9 {pid}`."),
        None => format!("Its log, which names its pid, is at {}.", log.display()),
    };
    let everything = if cfg!(windows) {
        "taskkill /IM wf-daemon.exe /F"
    } else {
        "pkill -f wf-daemon"
    };
    panic!(
        "a daemon is already listening on {address}, and this test did not start it.\n\
         That address belongs to this checkout's copy of this test alone, so it is \
         either a second run of it happening right now — two do not fit — or an \
         orphan of one that failed before its shutdown.\n\
         {named}\n\
         Only as a last resort, `{everything}` ends every daemon you have, the one \
         behind a live session included.\n\
         On Windows an orphan will otherwise block the next link of {DAEMON} with no \
         output at all."
    );
}

/// The pid the log last said was listening.
///
/// The line is `wf-daemon: pid 1234 listening on …`, written once per daemon as
/// it comes up, and the log is added to rather than replaced — so the last such
/// line is the daemon still running, and the ones above it are its ancestors.
fn pid_in_log(log: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(log).ok()?;
    text.lines()
        .rev()
        .filter(|line| line.contains(" listening on "))
        .find_map(|line| {
            line.split_once("pid ")?
                .1
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
}

#[tokio::test]
async fn the_app_starts_a_daemon_for_itself_and_can_stop_it_again() {
    let instance = instance();
    let data = std::env::temp_dir().join(format!("wf-{instance}"));
    std::env::set_var("WORKFLOW_INSTANCE", &instance);
    std::env::set_var("WORKFLOW_DATA_DIR", &data);

    let address = wf_tui::link::address();
    // Before the build, not after: a leftover daemon is exactly what stops the
    // build finishing, and an error beats a linker that says nothing.
    nothing_is_listening(&address).await;
    let _ = std::fs::remove_dir_all(&data);

    std::env::set_var("WORKFLOW_DAEMON", build_daemon());

    // **The runtime here is a current-thread one, as the app's is**, so this
    // task and the counter below share the one thread exactly the way the link
    // task and the frame do (T26). Let the counter get going first, then read
    // it either side of the start: if the finding, the log and the
    // `CreateProcess` happened here rather than on the blocking pool, nothing
    // else on this thread could have run at all and the count would stand
    // still.
    let drawing = Arc::new(AtomicUsize::new(0));
    let counting = Arc::clone(&drawing);
    let ticker = tokio::spawn(async move {
        loop {
            counting.fetch_add(1, Ordering::Relaxed);
            tokio::task::yield_now().await;
        }
    });
    tokio::task::yield_now().await;
    let before = drawing.load(Ordering::Relaxed);

    let pid = wf_tui::launch::start().await.expect("a daemon starts");
    // The guard before the assertion, not after it: a daemon is running by
    // now, and anything that panics with nothing holding it leaves one — which
    // is the failure T23 is about, and it would be this test that caused it.
    let mut started = Started { pid: Some(pid) };
    let during = drawing.load(Ordering::Relaxed);
    ticker.abort();
    assert!(
        during > before,
        "the thread that draws kept its turn while a daemon was being started"
    );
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
    // And it is readable in the one way anything reads it: the refusal above
    // hands this number to a person as the single process to end, in place of
    // the blunt instrument that ends every daemon they have. If the daemon ever
    // words that line differently, the advice quietly becomes a path and a
    // shrug, and nothing else would notice.
    assert_eq!(
        pid_in_log(&log),
        Some(pid),
        "the log names the pid it is on"
    );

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

#[test]
fn the_daemon_is_taken_from_what_cargo_said_it_built() {
    // Two artifacts with executables and one without, in the order cargo emits
    // them: a build script first, then the binary that is wanted. A reader
    // that takes the last executable of any name gets something that is not
    // the daemon — and the whole of T23 is not running a binary somebody else
    // built.
    //
    // The paths are spelled the way *this* platform spells them, and the
    // backslashes are doubled the way cargo doubles them, because that is what
    // arrives here. Writing a Windows path into this fixture on both platforms
    // proves nothing on unix: `file_name` only finds the last piece of a path
    // its own OS understands, so `C:\w\wf-daemon.exe` is one long filename
    // there and matches nothing. Undoing the escaping is the half that holds
    // everywhere, and it is asserted on its own below.
    let escaped = |p: &Path| p.display().to_string().replace('\\', r"\\");
    let dir = Path::new("w").join("target").join("debug");
    let exe = format!("wf-daemon{}", std::env::consts::EXE_SUFFIX);
    let script = dir.join("build").join("x-1").join(format!(
        "build-script-build{}",
        std::env::consts::EXE_SUFFIX
    ));
    let daemon = dir.join(&exe);
    let said = format!(
        "{{\"reason\":\"compiler-artifact\",\"executable\":\"{}\"}}\n\
         {{\"reason\":\"compiler-artifact\",\"executable\":null}}\n\
         {{\"reason\":\"compiler-artifact\",\"executable\":\"{}\"}}\n\
         {{\"reason\":\"build-finished\",\"success\":true}}",
        escaped(&script),
        escaped(&daemon),
    );
    assert_eq!(built_executable(&said, &exe), Some(daemon));
    assert_eq!(built_executable(&said, "wf-tui"), None);
    assert_eq!(built_executable("", &exe), None);
}

#[test]
fn a_doubled_backslash_comes_back_as_one() {
    // Pure string work, so it is the same answer on either platform — which is
    // why the Windows spelling lives here rather than in the test above. Cargo
    // doubles every backslash on Windows, and a reader that leaves them
    // doubled, or eats the letter after one, turns `\target\debug` into
    // something that names no file at all.
    assert_eq!(
        json_string(r#"C:\\w\\target\\debug\\wf-daemon.exe"}"#),
        Some(String::from(r"C:\w\target\debug\wf-daemon.exe"))
    );
    assert_eq!(json_string(r#""#), None);
    assert_eq!(json_string("never closed"), None);
}

#[test]
fn the_pid_to_kill_is_read_out_of_the_daemons_own_log() {
    // The refusal above hands this to a person as the one process to end; the
    // alternative it offers ends every daemon they have. Picking the wrong
    // number, or the first daemon the log ever held rather than the last, is
    // therefore worse than saying nothing.
    let log = std::env::temp_dir().join(format!("wf-pid-in-log-{}.txt", std::process::id()));
    std::fs::write(
        &log,
        "wf-daemon: pid 111 listening on \\\\.\\pipe\\a, serving C:\\w\n\
         wf-daemon: could not start pwsh: no\n\
         wf-daemon: stopped\n\
         wf-daemon: pid 222 listening on \\\\.\\pipe\\a, serving C:\\w\n",
    )
    .expect("a temp file");
    assert_eq!(pid_in_log(&log), Some(222));
    let _ = std::fs::remove_file(&log);

    assert_eq!(pid_in_log(Path::new("no-such-log")), None);
}

#[test]
fn the_instance_is_this_checkout_alone() {
    // The pipe name and %TEMP% are machine-wide, and this repo is worked in
    // several worktrees at once: a name shared between them races for one pipe
    // and deletes one run's data directory under another's daemon.
    assert_ne!(
        instance_for(r"C:\w\worktrees\one\crates\wf-tui"),
        instance_for(r"C:\w\worktrees\two\crates\wf-tui"),
        "two worktrees must not share a pipe name or a data directory"
    );
    // And fixed, which is the half that makes an orphan findable at all: a name
    // that changed per run could never be collided with, and the refusal below
    // would be dead code.
    assert_eq!(instance(), instance());
    assert!(instance().starts_with("wf-tui-launch-"));
}
