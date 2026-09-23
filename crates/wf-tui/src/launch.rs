//! Starting the background process, so there is only ever one thing to run.
//!
//! Until this, the app needed two terminals: one holding a daemon started by
//! hand, one holding the app, and a pane that told you the command if you had
//! forgotten. Now the app starts one when nothing answers.
//!
//! **Detached, and with no window.** On Windows `DETACHED_PROCESS` alone gives
//! both — the usual `CREATE_NO_WINDOW` alongside it is documented as ignored,
//! and the pair is cargo cult (the overview's library findings). On unix a
//! process group of its own does the same job: the daemon must survive the
//! terminal the app is in being closed, because the sessions it holds are the
//! whole point of it being a separate process.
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
    if let Some(set) = std::env::var_os("WORKFLOW_DAEMON").filter(|v| !v.is_empty()) {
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
        // Which is where `cargo build` puts it, and where the test binary is
        // not — so this asserts the shape of the answer, not that it is found.
        match program() {
            Ok(found) => assert!(found.is_file(), "{found:?}"),
            Err(e) => assert!(e.to_string().starts_with("no daemon at"), "{e}"),
        }
    }
}
