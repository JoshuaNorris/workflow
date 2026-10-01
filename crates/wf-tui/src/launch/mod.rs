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
//! **And holding nothing else of ours.** Detaching is not only about the
//! console. `CreateProcess` hands a child every handle the parent happens to
//! have marked inheritable at that instant, and `std::process::Command` asks
//! for exactly that with no way to narrow it — so a daemon started from a
//! terminal could be left holding that terminal's pipe, which is the other half
//! of what "detached" is supposed to mean. Not a story: during T26 a leaked
//! daemon held a test runner's output pipe and hung the whole command for ten
//! minutes, because nobody could see the pipe closed while it was open
//! somewhere. So on Windows `windows.rs` builds the process itself and names
//! the only handles the daemon is given (T29). On unix there is nothing to
//! build: every descriptor the standard library opens is close-on-exec
//! already, which is why `unix.rs` is a dozen lines of the standard library
//! and a note saying why.
//!
//! **Its output goes to a file**, added to rather than replaced. A daemon
//! nobody can see is a daemon whose complaints nobody can read, and "could not
//! start claude" is exactly the kind of line that is worth finding afterwards.
//! One started by hand still writes to the terminal it is in, which is why that
//! is still the better place to be while working on the daemon itself.
//!
//! **None of it happens on the thread that draws** (T26). Everything here is
//! ordinary blocking work — the file system, and the operating system's
//! process table — and the app's runtime is a current-thread one, so done in
//! the link task it would be done on the thread holding the frame. See
//! [`start`].

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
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

/// How large the log may get before the one we have becomes the one we had.
///
/// Truncating on every start was the only thing that had ever bounded this
/// file, and appending takes that away: nothing else trims it, and a daemon
/// that stays up for a week with a talkative session in it — every kill
/// escalation, every line the CLI says about trust — would grow it until the
/// disk noticed. A megabyte is tens of thousands of lines, far more than anyone
/// reads back and still small enough to open in an editor, and with the one
/// generation we keep the log costs two megabytes at worst.
///
/// Say plainly what this does **not** bound: the size is looked at when a
/// daemon is about to be started, so a daemon that stays up for a month is
/// still writing into one file that nothing trims. That is the right trade for
/// now — nothing here can reach inside a running daemon's inherited handle —
/// but it is a cap on restarts, not a cap on growth.
const CAP: u64 = 1024 * 1024;

/// The log, opened for a daemon we are about to start to inherit.
///
/// **Appending, never truncating.** Two apps on the same instance can both find
/// nothing answering and both start a daemon: the cool-off above is this
/// process's own state and coordinates nothing, and the single-instance lock is
/// taken by the *daemon*, after the spawn, in a different process — so losing
/// that race un-truncates nothing. Two truncating handles on one path keep
/// independent offsets, so one empties the file under the other and the
/// survivor's next write lands past a hole of NULs. Appending, the two
/// interleave lines instead, and the loser's "already running on <name>" — the
/// one line that explains what just happened — is still there to read.
fn log_at(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        // Ours alone, not merely present (T38). This is usually the first
        // thing on the machine to make the instance directory at all — the
        // app starts the daemon — so if it made it with the umask, as it did
        // until now, everything the daemon writes after it lands in the open.
        wf_core::dirs::private_dir(dir)?;
    }
    roll_over(path);
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

/// Past [`CAP`], the log we have becomes the single previous generation and the
/// next daemon starts a fresh one. The rename replaces any earlier `.old` — on
/// Windows as well as on unix — which is what keeps this to one generation
/// rather than a pile of them.
///
/// A rename that fails is not worth refusing to start a daemon over: a log we
/// could not move aside is still a log we can write to, and the alternative is
/// no daemon because its output was too long.
fn roll_over(path: &Path) {
    if std::fs::metadata(path).is_ok_and(|about| about.len() >= CAP) {
        let _ = std::fs::rename(path, previous(path));
    }
}

/// The previous generation's name: the same path with `.old` on the end, so the
/// two sit together in the directory and it is obvious which is which.
fn previous(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".old");
    PathBuf::from(name)
}

/// Start one, detached, in this directory. Returns its process id.
///
/// **Awaited, and the work is done elsewhere** (T26). Finding the program,
/// opening or rotating the log and `CreateProcess` are tens to a few hundred
/// milliseconds of disk and process-table work, and worse with a scanner
/// watching every one of those opens. The app's runtime is a current-thread
/// one and this is called from the link task, so done inline it was done on
/// the thread that draws — once at startup and again on every retry, the app
/// sitting still for each. Nothing was ever *lost* over it: the terminal is
/// read on a thread of its own and the keys drain afterwards. It was a hitch,
/// and [`tokio::task::spawn_blocking`] is the whole of the fix.
///
/// A panic inside is a panic on a blocking thread, which the hook notices like
/// any other (`crash`); the error made here is only so that this function has
/// something to return while the app is on its way out.
pub async fn start() -> io::Result<u32> {
    tokio::task::spawn_blocking(start_on_this_thread)
        .await
        .unwrap_or_else(|e| Err(io::Error::other(format!("could not start a daemon: {e}"))))
}

/// The blocking half of [`start`], and the only part that is not plumbing.
/// Separate so it is obvious at the call that nothing here is asynchronous: it
/// is a pile of ordinary system calls, run somewhere they can afford to be.
///
/// **The process id and nothing else** (T29): the handle to it is let go of as
/// soon as it exists, here as it was when this went through `Command`, so a
/// caller holding this number has to allow for the day it belongs to somebody
/// else.
fn start_on_this_thread() -> io::Result<u32> {
    let program = program()?;
    let out = log_at(&wf_core::dirs::log_file())?;
    spawn(&program, out).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("could not start {}: {e}", program.display()),
        )
    })
}

/// The Windows half: `CreateProcessW` by hand, for the one thing
/// `std::process::Command` has no way to say.
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::spawn;

/// The unix half, which is the standard library's, because there is nothing
/// here for us to arrange: everything it opens is close-on-exec, so the `exec`
/// keeps the three descriptors it is given and closes the rest on its own.
#[cfg(not(windows))]
mod unix;
#[cfg(not(windows))]
use unix::spawn;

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

    /// A directory of its own, emptied first.
    fn somewhere(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-log-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn say(log: &mut File, what: &str) {
        use std::io::Write;
        log.write_all(what.as_bytes()).expect("a line in the log");
    }

    /// A log at exactly the cap, ending in something we can recognise later.
    fn full(mark: &str) -> Vec<u8> {
        let mut bytes = vec![b'x'; CAP as usize - mark.len()];
        bytes.extend_from_slice(mark.as_bytes());
        bytes
    }

    #[test]
    fn two_daemons_starting_at_once_both_keep_what_they_said() {
        // The collision this is all for: two apps both find nothing answering
        // and both open this path within a moment of each other. Truncating,
        // the second emptied the first's file and the first's next line landed
        // past a hole of NULs.
        let path = somewhere("both").join("daemon.log");
        let mut first = log_at(&path).expect("the first daemon's log");
        let mut second = log_at(&path).expect("the second daemon's log");
        say(&mut first, "listening on wf\n");
        say(&mut second, "already running on wf\n");
        say(&mut first, "stopped\n");
        let text = std::fs::read_to_string(&path).expect("the log");
        assert!(text.contains("listening on wf"), "{text:?}");
        assert!(text.contains("already running on wf"), "{text:?}");
        assert!(text.contains("stopped"), "{text:?}");
        assert!(!text.contains('\0'), "and no gap where one wiped the other");
    }

    /// T38. Starting a daemon is usually what makes the instance directory in
    /// the first place, so the mode this sets is the mode everything the
    /// daemon writes afterwards inherits the protection of.
    #[cfg(unix)]
    #[test]
    fn the_log_lands_in_a_directory_no_other_account_can_enter() {
        use std::os::unix::fs::PermissionsExt;

        let dir = somewhere("private");
        // As an earlier run of this app would have left it.
        std::fs::create_dir_all(&dir).expect("the directory");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755))
            .expect("the mode the umask used to give it");
        drop(log_at(&dir.join("daemon.log")).expect("this daemon's log"));
        let mode = std::fs::metadata(&dir)
            .expect("the directory")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700, "{}", dir.display());
    }

    #[test]
    fn a_log_past_the_cap_is_moved_aside_and_the_next_one_starts_empty() {
        let path = somewhere("cap").join("daemon.log");
        std::fs::create_dir_all(path.parent().expect("its directory")).expect("the directory");
        std::fs::write(&path, full("the old one")).expect("a log that is too long");
        drop(log_at(&path).expect("the next daemon's log"));
        assert_eq!(
            std::fs::metadata(&path).map(|about| about.len()).ok(),
            Some(0),
            "the daemon starting now writes into an empty file"
        );
        let kept = std::fs::read(previous(&path)).expect("the one before it");
        assert!(
            kept.ends_with(b"the old one"),
            "and the old one is all there"
        );
    }

    #[test]
    fn only_one_generation_of_log_is_kept() {
        // Otherwise the cap bounds nothing: it would only decide how often we
        // start another file that is never removed.
        let path = somewhere("generations").join("daemon.log");
        std::fs::create_dir_all(path.parent().expect("its directory")).expect("the directory");
        for mark in ["first", "second", "third"] {
            std::fs::write(&path, full(mark)).expect("a log that is too long");
            drop(log_at(&path).expect("the next daemon's log"));
        }
        let kept = std::fs::read(previous(&path)).expect("the one before it");
        assert!(kept.ends_with(b"third"), "the most recent one we replaced");
        assert!(
            !previous(&previous(&path)).exists(),
            "and the generations do not pile up"
        );
    }

    #[test]
    fn a_log_under_the_cap_is_written_on_rather_than_started_again() {
        let path = somewhere("under").join("daemon.log");
        std::fs::create_dir_all(path.parent().expect("its directory")).expect("the directory");
        std::fs::write(&path, b"what the last daemon said\n").expect("a short log");
        let mut log = log_at(&path).expect("this daemon's log");
        say(&mut log, "and what this one says\n");
        let text = std::fs::read_to_string(&path).expect("the log");
        assert!(text.starts_with("what the last daemon said"), "{text:?}");
        assert!(!previous(&path).exists(), "nothing was moved aside");
    }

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
