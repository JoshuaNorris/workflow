//! Starting the background process, so there is only ever one thing to run.
//!
//! Until this, the app needed two terminals: one holding a daemon started by
//! hand, one holding the app, and a pane that told you the command if you had
//! forgotten. Now the app starts one when nothing answers.
//!
//! **Detached, and with no window.** On Windows `DETACHED_PROCESS` alone gives
//! both — the usual `CREATE_NO_WINDOW` alongside it is documented as ignored,
//! and the pair is cargo cult (the overview's library findings). That one is
//! watched working. On unix the daemon gets a process group of its own, which
//! is the documented way to keep it out of the terminal's hangup and Ctrl+C,
//! but nobody has yet watched a daemon survive its terminal closing on Linux —
//! this machine is Windows.
//!
//! **Its output goes to a file**, replaced on each start. A daemon nobody can
//! see is a daemon whose complaints nobody can read, and "could not start
//! claude" is exactly the kind of line that is worth finding afterwards. One
//! started by hand still writes to the terminal it is in, which is why that is
//! still the better place to be while working on the daemon itself.

use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The least time between two attempts to start one.
///
/// A daemon that starts and immediately exits — a port it cannot take, a
/// directory that has gone — would otherwise be started again every time the
/// connection is retried, which is not a fix and is a fork bomb with a timer.
pub const COOL_OFF: Duration = Duration::from_secs(3);

/// `WORKFLOW_DAEMON`, or the daemon beside this binary.
///
/// Beside, rather than on `PATH`: a checkout built with `cargo build` puts both
/// in the same directory, and picking up a different build of the daemon from
/// somewhere else is exactly the mismatch the handshake exists to catch.
pub fn program() -> io::Result<PathBuf> {
    named(std::env::var_os("WORKFLOW_DAEMON").filter(|v| !v.is_empty()))
}

/// The same, with the override handed in rather than read. Two tests want to
/// ask this question without changing the environment out from under a third.
fn named(explicit: Option<std::ffi::OsString>) -> io::Result<PathBuf> {
    if let Some(set) = explicit {
        return Ok(PathBuf::from(set));
    }
    let me = std::env::current_exe()?;
    let beside = me
        .parent()
        .ok_or_else(|| io::Error::other("this binary has no directory"))?
        .join(if cfg!(windows) {
            "wf-daemon.exe"
        } else {
            "wf-daemon"
        });
    if !beside.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no daemon at {}", beside.display()),
        ));
    }
    Ok(beside)
}

/// Start one, detached, in this directory. Returns its process id.
pub fn start() -> io::Result<u32> {
    let program = program()?;
    let log = wf_core::dirs::log_file();
    if let Some(dir) = log.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let out = std::fs::File::create(&log)?;
    let errors = out.try_clone()?;
    let mut command = Command::new(&program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(errors));
    detach(&mut command);
    command.spawn().map(|child| child.id()).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("could not start {}: {e}", program.display()),
        )
    })
}

#[cfg(windows)]
fn detach(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    /// No console window, and it outlives the one we are in. Both, from this
    /// one flag.
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    command.creation_flags(DETACHED_PROCESS);
}

#[cfg(not(windows))]
fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    // Its own process group, so the terminal's Ctrl+C and its hangup on close
    // reach the app and not the daemon.
    command.process_group(0);
}

/// Whether it is worth starting one now: nothing is running, and we have not
/// just tried.
pub fn worth_trying(reason: &str, last: Option<Instant>, now: Instant) -> bool {
    if !not_running(reason) {
        return false;
    }
    last.is_none_or(|at| now.duration_since(at) >= COOL_OFF)
}

/// Whether "could not connect" means "there is no daemon" rather than "there is
/// one and something is wrong". Only the first is ours to fix by starting one:
/// a socket we are not allowed to open belongs to somebody else, and starting a
/// second daemon would not get us in.
fn not_running(reason: &str) -> bool {
    reason == "not running"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_absence_of_a_daemon_is_worth_starting_one_for() {
        let now = Instant::now();
        assert!(worth_trying("not running", None, now));
        assert!(!worth_trying(
            "the daemon's socket belongs to someone else",
            None,
            now
        ));
    }

    #[test]
    fn one_that_will_not_stay_up_is_not_started_over_and_over() {
        let now = Instant::now();
        let just_now = now - Duration::from_millis(500);
        assert!(!worth_trying("not running", Some(just_now), now));
        assert!(worth_trying("not running", Some(now - COOL_OFF), now));
    }

    #[test]
    fn the_daemon_is_looked_for_beside_this_binary() {
        // Whether it is *there* depends on what has been built, so that is not
        // what this asserts. Where we looked is the decision, and it is in both
        // answers: the path we found, or the path in the complaint.
        let beside = std::env::current_exe()
            .expect("this test binary")
            .parent()
            .expect("its directory")
            .to_path_buf();
        let looked_in = match named(None) {
            Ok(found) => found,
            Err(e) => {
                let said = e.to_string();
                let at = said
                    .strip_prefix("no daemon at ")
                    .unwrap_or_else(|| panic!("{said}"));
                PathBuf::from(at)
            }
        };
        assert_eq!(looked_in.parent(), Some(beside.as_path()), "{looked_in:?}");
        assert!(looked_in
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("wf-daemon")));
    }

    #[test]
    fn an_explicit_daemon_wins_over_the_one_beside_us() {
        // `WORKFLOW_DAEMON` is how the tests point at a build that is not
        // beside them, so it has to actually take precedence — including over a
        // daemon that really is beside us.
        let named = named(Some("C:/somewhere/else/wf-daemon.exe".into()));
        assert_eq!(
            named.expect("the one we named"),
            PathBuf::from("C:/somewhere/else/wf-daemon.exe")
        );
    }
}
