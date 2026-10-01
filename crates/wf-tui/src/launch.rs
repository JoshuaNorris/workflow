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
//! somewhere. So on Windows this file builds the process itself and names the
//! only handles the daemon is given (T29). On unix there is nothing to build:
//! every descriptor the standard library opens is close-on-exec already.
//!
//! **Its output goes to a file**, added to rather than replaced. A daemon
//! nobody can see is a daemon whose complaints nobody can read, and "could not
//! start claude" is exactly the kind of line that is worth finding afterwards.
//! One started by hand still writes to the terminal it is in, which is why that
//! is still the better place to be while working on the daemon itself.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(not(windows))]
use self::unix::spawn;
#[cfg(windows)]
use self::windows::spawn;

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
        std::fs::create_dir_all(dir)?;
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
/// The process id and nothing else: the handle to it is let go of as soon as
/// it exists, here as it was when this went through `Command`, so a caller
/// holding this number has to allow for the day it belongs to somebody else.
pub fn start() -> io::Result<u32> {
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
mod windows {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::marker::PhantomData;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle};
    use std::path::Path;
    use std::ptr::{null, null_mut};

    use windows_sys::Win32::Foundation::{
        CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT,
    };
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
        UpdateProcThreadAttribute, DETACHED_PROCESS, EXTENDED_STARTUPINFO_PRESENT,
        LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        STARTF_USESTDHANDLES, STARTUPINFOEXW,
    };

    /// Nothing to read, and everything it says in the log.
    pub fn spawn(program: &Path, out: File) -> io::Result<u32> {
        // Opened for reading *and* writing, which is what the standard library
        // does for a null stdin: a child that writes to the handle it was given
        // for stdin gets a write that goes nowhere rather than a refusal.
        let nothing = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("NUL")?;
        detached(program, nothing.as_handle(), out.as_handle())
    }

    /// Start `program` with **these two handles and nothing else of ours**.
    ///
    /// Three things have to be true together, which is why they are one
    /// function: the handles have to be inheritable, `bInheritHandles` has to
    /// stay `TRUE`, and the attribute list has to name them. Take away the
    /// first or the second and the daemon starts with no log to complain into;
    /// take away the third and it gets everything we are holding, which is the
    /// bug this exists for.
    ///
    /// **`program` is a path, and is not looked for on `PATH`.** `Command`
    /// would have searched, and its search is the one part of it worth having;
    /// a hand-rolled approximation of it is worse than not having it at all,
    /// because the failure is "started the wrong binary" rather than "did not
    /// start". Everything that names the daemon names it by a path already —
    /// the binary beside this one, or `WORKFLOW_DAEMON` pointed at a build —
    /// so the narrower contract costs nothing, and it refuses a `wf-daemon.exe`
    /// sitting in whatever directory the app happened to be started from.
    fn detached(
        program: &Path,
        input: BorrowedHandle<'_>,
        out: BorrowedHandle<'_>,
    ) -> io::Result<u32> {
        let handles = [raw(input), raw(out)];
        // Both guards are held across the call below and dropped after it, and
        // the order matters to neither.
        let _inheritable = Inheritable::these(&handles)?;
        let mut attributes = Attributes::naming(&handles)?;

        let mut how: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        how.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        how.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        how.StartupInfo.hStdInput = handles[0];
        // One handle for both, as `2>&1` is: inheritance keeps the value, so
        // the daemon's stdout and stderr are the same open file and its lines
        // interleave in the order it wrote them rather than by buffer.
        how.StartupInfo.hStdOutput = handles[1];
        how.StartupInfo.hStdError = handles[1];
        how.lpAttributeList = attributes.as_ptr();

        let whole = wide(program.as_os_str())?;
        // Quoted, so a path with a space in it is one argument and not two.
        // A Windows path cannot contain `"`, so there is nothing to escape.
        let mut line = wide(&quoted(program))?;
        let mut started: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the program name and the command line are NUL-terminated and
        // outlive the call, and the command line is the mutable buffer the call
        // is allowed to write in. `how` is the extended form, says so in both
        // the flag and its own `cb`, and its attribute list is alive until
        // after this returns. The handles it names are open here and are
        // inheritable for as long as `_inheritable` is. Nothing is read out of
        // `started` unless the call said it succeeded.
        let went = unsafe {
            CreateProcessW(
                whole.as_ptr(),
                line.as_mut_ptr(),
                null(),
                null(),
                // `TRUE`, and it has to be: the attribute list is only
                // consulted when inheritance is on, so this plus an empty list
                // is how "nothing" would be spelled.
                1,
                DETACHED_PROCESS | EXTENDED_STARTUPINFO_PRESENT,
                // The environment and the directory we are in, both inherited,
                // which is what `Command` does when neither is set.
                null(),
                null(),
                (&raw const how).cast(),
                &mut started,
            )
        };
        if went == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: two handles this call has just given us, closed once each.
        // Letting go of them does not end the process — it is detached, and
        // this is the same letting go that dropping a `Child` did.
        unsafe {
            CloseHandle(started.hThread);
            CloseHandle(started.hProcess);
        }
        Ok(started.dwProcessId)
    }

    fn raw(handle: BorrowedHandle<'_>) -> HANDLE {
        handle.as_raw_handle() as HANDLE
    }

    /// Our own handles, inheritable for as long as this is alive and no longer.
    ///
    /// Marking them and then putting them back is the narrowest window we can
    /// make: anything else in this process spawning a child *during* the call
    /// below would still be handed these two, which is the race the standard
    /// library takes a lock against. Nothing else in this app starts a process,
    /// so the window is closed by there being nobody to race rather than by a
    /// lock — and that is a fact about this app, worth re-checking the day a
    /// second thing spawns.
    struct Inheritable<'a>(&'a [HANDLE]);

    impl<'a> Inheritable<'a> {
        fn these(handles: &'a [HANDLE]) -> io::Result<Inheritable<'a>> {
            // Grown one at a time, so that a failure half way puts back exactly
            // the flags it has changed and no others.
            let mut marked = Inheritable(&handles[..0]);
            for (at, &handle) in handles.iter().enumerate() {
                // SAFETY: a handle we own, open for the whole of this; the one
                // bit named in the mask is the only one touched.
                let set = unsafe {
                    SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
                };
                if set == 0 {
                    return Err(io::Error::last_os_error());
                }
                marked.0 = &handles[..=at];
            }
            Ok(marked)
        }
    }

    impl Drop for Inheritable<'_> {
        fn drop(&mut self) {
            for &handle in self.0 {
                // SAFETY: the same handles, still open — this runs before the
                // files that own them are dropped. A failure here would only
                // mean a handle stayed inheritable, which the next spawn's own
                // list would narrow anyway, so there is nothing to report.
                unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
            }
        }
    }

    /// The attribute list, holding the one attribute that matters.
    ///
    /// The lifetime is not decoration: `UpdateProcThreadAttribute` stores the
    /// *pointer* to the handles rather than copying them, and the array is read
    /// when the process is created. A list that outlived its handles would hand
    /// `CreateProcessW` a dangling pointer, and this is what stops that
    /// compiling.
    struct Attributes<'a> {
        /// `usize` rather than `u8`: the list is a structure of pointers, and
        /// the element type is the only thing that promises the allocation is
        /// aligned for them.
        room: Vec<usize>,
        handles: PhantomData<&'a [HANDLE]>,
    }

    impl<'a> Attributes<'a> {
        fn naming(handles: &'a [HANDLE]) -> io::Result<Attributes<'a>> {
            let mut bytes = 0usize;
            // SAFETY: the documented two-call form. The first call is expected
            // to fail and is asked only for the size, which it writes into
            // `bytes`; nothing is read through the null list.
            unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut bytes) };
            if bytes == 0 {
                return Err(io::Error::last_os_error());
            }
            let mut list = Attributes {
                room: vec![0; bytes.div_ceil(std::mem::size_of::<usize>())],
                handles: PhantomData,
            };
            // SAFETY: the buffer is at least the size the call just asked for
            // and is aligned for pointers, and the count matches the one
            // attribute added below.
            if unsafe { InitializeProcThreadAttributeList(list.as_ptr(), 1, 0, &mut bytes) } == 0 {
                // Nothing to delete: the list was never initialised, and
                // `Drop` has not been given this one yet.
                return Err(io::Error::last_os_error());
            }
            // SAFETY: an initialised list; the attribute and the type of the
            // value given for it agree, the size is that array's size in bytes,
            // and the array outlives the list by the lifetime above. The two
            // out-parameters are the documented nulls.
            let told = unsafe {
                UpdateProcThreadAttribute(
                    list.as_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr().cast(),
                    std::mem::size_of_val(handles),
                    null_mut(),
                    null(),
                )
            };
            if told == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(list)
        }

        fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            self.room.as_mut_ptr().cast()
        }
    }

    impl Drop for Attributes<'_> {
        fn drop(&mut self) {
            // SAFETY: a list this type initialised and nothing else owns,
            // deleted once, before the memory under it goes.
            unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
        }
    }

    /// `"<path>"`, the whole command line for a daemon that takes no arguments.
    fn quoted(program: &Path) -> std::ffi::OsString {
        let mut line = std::ffi::OsString::from("\"");
        line.push(program.as_os_str());
        line.push("\"");
        line
    }

    /// What the wide calls want: UTF-16, NUL-terminated.
    ///
    /// A NUL of its own would end the string early and name a different file,
    /// so one is a refusal rather than a truncation — the same answer the
    /// standard library gives.
    fn wide(text: &OsStr) -> io::Result<Vec<u16>> {
        let mut encoded: Vec<u16> = text.encode_wide().collect();
        if encoded.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a NUL in the path to the daemon",
            ));
        }
        encoded.push(0);
        Ok(encoded)
    }

    #[cfg(test)]
    mod tests {
        //! **The handle that must not travel, watched not travelling.**
        //!
        //! A leaked handle is awkward to assert because the thing that notices
        //! it is somebody else's `read` never returning — which is the hang
        //! T29 came out of, and is the last thing a test should do. These two
        //! turn it round: a pipe reports the end of itself when the *last*
        //! writer lets go, so after we close our own write end, end-of-file is
        //! the child saying "I never had this" and silence is the child saying
        //! "I have it". The read is on a thread with a deadline, so the answer
        //! is a verdict rather than a wedged suite.
        //!
        //! The first test is the premise: it is the standard library being
        //! watched doing the thing this module exists to stop, and the day it
        //! stops doing it, that test says so and this module can go.

        use super::*;

        use std::io::Read;
        use std::os::windows::io::FromRawHandle;
        use std::path::PathBuf;
        use std::process::{Command, Stdio};
        use std::sync::mpsc;
        use std::time::Duration;

        use windows_sys::Win32::Foundation::STILL_ACTIVE;
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
        use windows_sys::Win32::System::Pipes::CreatePipe;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_TERMINATE,
        };

        #[test]
        fn the_standard_librarys_spawn_still_gives_a_child_everything_we_hold() {
            use std::os::windows::process::CommandExt;

            let (reader, write) = canary();
            let mut child = Command::new(shell())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(DETACHED_PROCESS)
                .spawn()
                .expect("a shell waiting on a line");
            // Short on purpose: what this expects is *no* answer, and while
            // the child holds the write end the read cannot return however
            // slow the machine is. Waiting longer would buy nothing.
            let held = still_held(reader, write, Duration::from_millis(250));
            let was_up = child.try_wait().ok().flatten().is_none();
            // Ended before anything is asserted, on every path out (T23).
            let _ = child.kill();
            let _ = child.wait();
            assert!(was_up, "the child had already gone; this proved nothing");
            assert!(
                held,
                "`Command` no longer hands a child every inheritable handle we are \
                 holding, so the list this module builds may have stopped being needed"
            );
        }

        #[test]
        fn a_daemon_we_start_gets_the_two_handles_we_named_and_nothing_else() {
            let (reader, write) = canary();
            let (theirs, ours) = pipe();
            let out = somewhere_to_write();
            let pid = detached(&shell(), theirs.as_handle(), out.as_handle())
                .expect("a shell waiting on a line");
            // Generous, because here an answer is what is expected and it
            // arrives the moment the last writer lets go.
            let held = still_held(reader, write, Duration::from_secs(10));
            // Ended — and asked whether it was still up — before anything is
            // asserted: a child that had already exited would have let go of
            // the pipe for the wrong reason and made this pass for it.
            let was_up = end(pid);
            drop(ours);
            assert!(was_up, "the child had already gone; this proved nothing");
            assert!(
                !held,
                "the daemon we started is holding a pipe that is none of its business"
            );
        }

        /// A pipe whose write end is inheritable: the handle a child has no
        /// business being given. The read end is ours and is marked not to
        /// travel — a child holding that open as well would stop the pipe ever
        /// reporting its end, and both tests would read the same.
        fn canary() -> (File, HANDLE) {
            let mut read: HANDLE = null_mut();
            let mut write: HANDLE = null_mut();
            let shared = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: null_mut(),
                bInheritHandle: 1,
            };
            // SAFETY: two out-parameters we own and attributes that live
            // across the call; nothing is read unless it succeeded.
            let made = unsafe { CreatePipe(&mut read, &mut write, &shared, 0) };
            assert_ne!(made, 0, "a pipe: {}", io::Error::last_os_error());
            // SAFETY: our own read end, and one named bit of its flags.
            unsafe { SetHandleInformation(read, HANDLE_FLAG_INHERIT, 0) };
            // SAFETY: a handle just given to us and handed straight on; the
            // `File` is the only owner from here.
            (unsafe { File::from_raw_handle(read) }, write)
        }

        /// A plain pipe, neither end inheritable. The end the child needs is
        /// marked by the spawn itself, which is part of what is under test.
        fn pipe() -> (File, File) {
            let mut read: HANDLE = null_mut();
            let mut write: HANDLE = null_mut();
            // SAFETY: as above, with the default attributes.
            let made = unsafe { CreatePipe(&mut read, &mut write, null(), 0) };
            assert_ne!(made, 0, "a pipe: {}", io::Error::last_os_error());
            // SAFETY: two handles just given to us, each with one owner.
            unsafe { (File::from_raw_handle(read), File::from_raw_handle(write)) }
        }

        /// Whether anything still holds the write end once we have let go of
        /// ours. End-of-file says nobody does.
        fn still_held(mut reader: File, write: HANDLE, patience: Duration) -> bool {
            // SAFETY: our own write end, closed once; `reader` keeps the pipe
            // itself alive.
            unsafe { CloseHandle(write) };
            let (said, heard) = mpsc::channel();
            // On a thread, because a read on a pipe has no deadline of its own
            // and the failure under test is a read that never returns.
            std::thread::spawn(move || {
                let mut ignored = Vec::new();
                let _ = reader.read_to_end(&mut ignored);
                let _ = said.send(());
            });
            heard.recv_timeout(patience).is_err()
        }

        /// The one program every Windows has that waits to be told something.
        /// With its input a pipe nobody writes to, it stays up until we end it.
        fn shell() -> PathBuf {
            std::env::var_os("COMSPEC")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"))
        }

        /// Somewhere for the child's own noise to go, so it is not a third
        /// handle nobody accounted for.
        fn somewhere_to_write() -> File {
            let path = std::env::temp_dir().join(format!("wf-handles-{}.log", std::process::id()));
            File::create(path).expect("a file for the child to write into")
        }

        /// End it, and say whether it was still running when we asked.
        fn end(pid: u32) -> bool {
            // SAFETY: plain Win32 on a pid; the handle is closed before
            // returning and nothing is read unless the call succeeded.
            unsafe {
                let handle = OpenProcess(
                    PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                    0,
                    pid,
                );
                if handle.is_null() {
                    return false;
                }
                let mut code = 0u32;
                let up = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE as u32;
                TerminateProcess(handle, 1);
                CloseHandle(handle);
                up
            }
        }
    }
}

/// The unix half, which is the standard library's, because there is nothing
/// here to fix: everything it opens is close-on-exec, so an `exec` keeps the
/// three descriptors named below and closes the rest on its own.
#[cfg(not(windows))]
mod unix {
    use std::fs::File;
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};

    pub fn spawn(program: &Path, out: File) -> io::Result<u32> {
        use std::os::unix::process::CommandExt;
        let errors = out.try_clone()?;
        Command::new(program)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(errors))
            // Its own process group, so the terminal's Ctrl+C and its hangup on
            // close reach the app and not the daemon.
            .process_group(0)
            .spawn()
            .map(|child| child.id())
    }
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
