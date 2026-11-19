//! The Windows half of containment: one job object per session.
//!
//! Split out of `contain.rs` when that file reached the 500-line limit (Rule
//! 3). The seam is the obvious one — this file is everything that only makes
//! sense on Windows, and `mod.rs` is the shape both platforms share. The
//! reasoning that governs all of it, including the assign-after-spawn window
//! this narrows and reports on, is in `mod.rs`.

use std::ptr::null;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use portable_pty::Child;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, FILETIME, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
    JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::contain::{spare, Survivors};
use crate::log;

/// What a terminated tree is told to report. Nothing reads it — every path
/// that terminates a job has already marked the session as one we stopped,
/// and `Session::stop` reports those with no code at all — but a process
/// killed by us should not be able to masquerade as one that exited
/// cleanly if that ever changes.
pub(super) const KILLED: u32 = 137;

pub struct Inner {
    job: HANDLE,
    /// The child's own process id, once there is one. Kept for the one
    /// question asked after the session has ended: what is still running
    /// that this child started (T16).
    child: u32,
    /// When the child was created, as the platform counts it.
    ///
    /// Windows never clears a dead parent's recorded process id, so a process
    /// whose own parent exited long ago goes on pointing at that number — and
    /// the day our child is given it, that stranger starts claiming to be
    /// ours. On this machine, 4 of 474 live processes name a parent id whose
    /// current owner is younger than they are. Anything our child started was
    /// created after our child was, so this is the line that tells the two
    /// apart. `None` if the platform would not say, in which case the check
    /// is simply not made.
    born: Option<u64>,
    /// The apps an archived session was ended without: processes still in
    /// the job that are to be left running (see `Hold::spare_apps`). Empty
    /// for every other ending.
    spared: Mutex<Vec<u32>>,
}

// SAFETY: a job handle is a kernel handle, not bound to a thread, and
// every use of it below is one call that takes it by value.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

impl Inner {
    pub fn ready() -> Inner {
        // SAFETY: an unnamed job with default security; the handle is
        // checked for null before anything is done with it, and it is
        // closed in `Drop`.
        let job = unsafe { CreateJobObjectW(null(), null()) };
        if job.is_null() {
            log(format_args!(
                "no job object for this session ({}); what it starts will outlive it",
                std::io::Error::last_os_error()
            ));
            return Inner {
                job,
                child: 0,
                born: None,
                spared: Mutex::new(Vec::new()),
            };
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the structure and its size agree, and the class is the
        // one that structure belongs to.
        let limited = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if limited == 0 {
            log(format_args!(
                "this session's job will not close on our death ({}); a daemon that is \
                 killed outright will orphan what it started",
                std::io::Error::last_os_error()
            ));
        }
        Inner {
            job,
            child: 0,
            born: None,
            spared: Mutex::new(Vec::new()),
        }
    }

    /// **The whole of the assign-after-spawn window is this function.**
    /// Everything else the job needs was done before the child existed, so
    /// nothing between `CreateProcess` returning and the call below is
    /// ours to remove (T16).
    pub fn take(&mut self, child: &(dyn Child + Send + Sync)) {
        if self.job.is_null() {
            return;
        }
        match child.as_raw_handle() {
            // SAFETY: the child's handle is owned by the child, which
            // outlives this call.
            Some(handle) => {
                if unsafe { AssignProcessToJobObject(self.job, handle as HANDLE) } == 0 {
                    log(format_args!(
                        "this session is not in a job of its own ({}); what it starts will \
                         outlive it",
                        std::io::Error::last_os_error()
                    ));
                }
                // **After** the assign, and only because it is bookkeeping:
                // the window closes on the line above, and nothing that is
                // not containment belongs in front of it.
                self.born = born(handle as HANDLE);
            }
            None => log(format_args!(
                "no handle for this session's child; what it starts will outlive it"
            )),
        }
        self.child = child.process_id().unwrap_or(0);
    }

    /// Live processes our child started, and whether the job held them.
    ///
    /// The subtree rather than the first level: the classic leak is a shim —
    /// our child starts `cmd /c something`, the shim starts the worker and
    /// leaves — so the process worth finding is usually a grandchild. The
    /// walk goes through whatever it finds, held or escaped, and only stops
    /// where the snapshot stops.
    ///
    /// **It is a lower bound, and cannot be anything else.** A chain whose
    /// middle has already exited is broken in the snapshot: the worker's
    /// recorded parent id names a process that is no longer listed, and
    /// Windows keeps no other record of who started it. What this finds is
    /// everything still reachable, which is more than the direct children and
    /// less than the truth.
    pub fn escaped(&self) -> Survivors {
        let mut found = Survivors::default();
        if self.child == 0 || self.job.is_null() {
            return found;
        }
        let processes = snapshot();
        // Breadth-first from our child, through everything that turns out to
        // be ours. `seen` is not an optimisation: a recycled process id can
        // point a subtree back at itself, and a walk without it would not end.
        let mut ours = vec![self.child];
        let mut seen = vec![self.child];
        let mut at = 0;
        while at < ours.len() {
            let parent = ours[at];
            at += 1;
            for &(pid, ppid) in &processes {
                if ppid != parent || pid == parent || seen.contains(&pid) {
                    continue;
                }
                seen.push(pid);
                match self.look(pid) {
                    // Ours either way, so the walk carries on through it.
                    Verdict::Escaped => {
                        found.escaped.push(pid);
                        ours.push(pid);
                    }
                    Verdict::Unreadable => {
                        found.unreadable.push(pid);
                        ours.push(pid);
                    }
                    Verdict::Held => ours.push(pid),
                    Verdict::Stranger => {}
                }
            }
        }
        found
    }

    /// What one candidate turns out to be.
    ///
    /// Three answers where there were two. "The platform would not say" is
    /// not "it is fine": `PROCESS_QUERY_LIMITED_INFORMATION` is refused
    /// against an elevated or protected process, which is exactly the
    /// installer-or-updater shape that gets through the window and then holds
    /// the directory open. Reported as its own thing rather than swallowed.
    fn look(&self, pid: u32) -> Verdict {
        // SAFETY: plain Win32 on a pid; the handle is closed before
        // returning and nothing is read unless the call succeeded.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                // A refusal and a departure arrive the same way and are not
                // the same news.
                let why = std::io::Error::last_os_error().raw_os_error();
                return match why {
                    Some(code) if code == ERROR_ACCESS_DENIED as i32 => Verdict::Unreadable,
                    _ => Verdict::Stranger,
                };
            }
            let mut code = 0u32;
            let running = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE as u32;
            let theirs = born(handle);
            let mut in_job = 0i32;
            let asked = IsProcessInJob(handle, self.job, &mut in_job);
            CloseHandle(handle);

            if !running {
                return Verdict::Stranger;
            }
            match (theirs, self.born) {
                // Older than our child, so its parent id is pointing at
                // whoever held that number before we did.
                (Some(theirs), Some(ours)) if theirs < ours => return Verdict::Stranger,
                // It opened and then would not say when it started, which is
                // the same kind of silence as the job question.
                (None, Some(_)) => return Verdict::Unreadable,
                _ => {}
            }
            if asked == 0 {
                return Verdict::Unreadable;
            }
            if in_job != 0 {
                Verdict::Held
            } else {
                Verdict::Escaped
            }
        }
    }

    /// Nothing: there is no signal on Windows, and
    /// `GenerateConsoleCtrlEvent` needs a console this process does not
    /// have. The interrupt byte written into the PTY is the whole of the
    /// asking, and it has already been written.
    pub fn hangup(&self) {}

    pub fn force(&self, spare_apps: bool) {
        if self.job.is_null() {
            return;
        }
        if spare_apps {
            let apps = spare::apps_in(self.job);
            if !apps.is_empty() {
                // Released first, so that closing the job later does not end
                // what is being kept; then everything else, by hand.
                spare::release(self.job);
                spare::end_all_but(self.job, &apps);
                *self.spared.lock().expect("spared lock") = apps;
                return;
            }
        }
        // SAFETY: our own job handle, still open.
        unsafe { TerminateJobObject(self.job, KILLED) };
    }

    pub fn settled(&self, within: Duration) {
        if self.job.is_null() {
            return;
        }
        let until = Instant::now() + within;
        let spared = self.spared.lock().expect("spared lock").clone();
        loop {
            if spared.is_empty() {
                if self.running() == 0 {
                    return;
                }
            } else if spare::end_all_but(self.job, &spared) == 0 {
                // Anything the CLI started between the first pass and now is
                // ended here too; what is left is only what was spared.
                return;
            }
            if Instant::now() >= until {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// How many processes the job still has in it.
    fn running(&self) -> u32 {
        let mut counts: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { std::mem::zeroed() };
        let mut len = 0u32;
        // SAFETY: the structure and its size agree with the class asked
        // for, and nothing is read unless the call succeeded.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job,
                JobObjectBasicAccountingInformation,
                (&raw mut counts).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                &mut len,
            )
        };
        if ok == 0 {
            return 0;
        }
        counts.ActiveProcesses
    }

    pub fn is_process(pid: u32, start: Option<u64>) -> bool {
        // SAFETY: plain Win32 on a pid; the handle is closed before
        // returning and nothing is read unless the call succeeded.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code = 0u32;
            let running = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE as u32;
            let same = match start {
                None => true,
                Some(start) => {
                    let zero = FILETIME {
                        dwLowDateTime: 0,
                        dwHighDateTime: 0,
                    };
                    let (mut created, mut a, mut b, mut c) = (zero, zero, zero, zero);
                    GetProcessTimes(handle, &mut created, &mut a, &mut b, &mut c) != 0
                        && (u64::from(created.dwHighDateTime) << 32
                            | u64::from(created.dwLowDateTime))
                            == start
                }
            };
            CloseHandle(handle);
            running && same
        }
    }

    pub fn alive(pid: u32) -> bool {
        // SAFETY: plain Win32 on a pid; the handle is closed before
        // returning and nothing is read unless the call succeeded.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            // A process that really did exit with 259 reads as running
            // here. Windows has no way to tell the two apart through this
            // call, and this is test support rather than daemon logic.
            ok != 0 && code == STILL_ACTIVE as u32
        }
    }
}

/// What one candidate process turns out to be.
enum Verdict {
    /// Running, ours, and the job never held it.
    Escaped,
    /// Running, ours, and in the job: contained, and on its way out.
    Held,
    /// Gone, or never ours — a process older than our child, whose recorded
    /// parent id is pointing at whoever had that number before.
    Stranger,
    /// The platform would not say. Not the same as "fine".
    Unreadable,
}

/// When a process was created, as a single number. `None` when the platform
/// would not say.
fn born(handle: HANDLE) -> Option<u64> {
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut ignored = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: four out-parameters of the type the call wants, all owned
    // here; nothing is read unless it succeeded.
    let ok = unsafe {
        GetProcessTimes(
            handle,
            &mut created,
            &mut ignored,
            &mut ignored,
            &mut ignored,
        )
    };
    if ok == 0 {
        return None;
    }
    Some(((created.dwHighDateTime as u64) << 32) | created.dwLowDateTime as u64)
}

/// Every live process and the process id it records as its parent.
///
/// **The one process walk in this tree, and it never decides a kill.** It is
/// taken after the killing is over and its answer goes in the log; the module
/// note on not walking trees is about the kill path, which still asks the
/// kernel one question and no more. The one other use is archiving's, in
/// [`super::spare`], and that only ever decides what is *not* ended.
pub(super) fn snapshot() -> Vec<(u32, u32)> {
    // SAFETY: a snapshot of the process list, walked with the entry size the
    // API asks for and closed before returning. Nothing is read unless the
    // call succeeded.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32 = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32>() as u32;
        let mut all = Vec::new();
        let mut more = Process32First(snapshot, &mut entry);
        while more != 0 {
            all.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        all
    }
}

impl Drop for Inner {
    /// Closing the last handle to the job ends everything in it, which is
    /// the guarantee this whole module is for: a daemon that goes away
    /// takes its sessions' processes with it.
    fn drop(&mut self) {
        if !self.job.is_null() {
            // SAFETY: closed once, from the one owner.
            unsafe { CloseHandle(self.job) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// The whole of the recycled-parent check rests on these numbers being
    /// comparable, and a `FILETIME` is two halves that have to go back
    /// together the right way round. A process started now is younger than
    /// this one; if the halves were swapped, or the call's answer thrown
    /// away, it would not be.
    #[test]
    fn a_process_started_now_is_younger_than_this_one() {
        // SAFETY: a pseudo-handle to ourselves, which needs no closing.
        let ours = born(unsafe { GetCurrentProcess() }).expect("our own start time");
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/c", "exit"])
            .spawn()
            .expect("a process every Windows has");
        // Read before reaping: a handle we have waited on may be released.
        let theirs = born(child.as_raw_handle_for_test()).expect("its start time");
        let _ = child.wait();
        assert!(
            theirs >= ours,
            "a process started now reads as older than this one: {theirs} < {ours}"
        );
    }

    /// `std::process::Child` has no stable accessor for its handle, so the
    /// test reaches for the one the standard library does expose.
    trait RawHandleForTest {
        fn as_raw_handle_for_test(&self) -> HANDLE;
    }

    impl RawHandleForTest for std::process::Child {
        fn as_raw_handle_for_test(&self) -> HANDLE {
            use std::os::windows::io::AsRawHandle;
            AsRawHandle::as_raw_handle(self) as HANDLE
        }
    }
}
