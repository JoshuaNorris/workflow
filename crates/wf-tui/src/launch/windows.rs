//! The Windows half of starting one: `CreateProcessW` by hand, for the one
//! thing `std::process::Command` has no way to say.
//!
//! Split out of `launch.rs` when the handle list landed and that file reached
//! 464 of the 500 non-test lines (Rule 3, and T28's lesson about doing it
//! before the limit rather than after). The seam is the one the daemon's
//! `contain` module already uses: this file is everything that only makes
//! sense on Windows, and `mod.rs` is the shape both platforms share. *Why* a
//! daemon may hold nothing of ours is in `mod.rs`; how that is arranged is
//! here.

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
fn detached(program: &Path, input: BorrowedHandle<'_>, out: BorrowedHandle<'_>) -> io::Result<u32> {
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
            let set =
                unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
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
