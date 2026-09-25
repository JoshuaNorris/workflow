//! The Windows half of containment: one job object per session.
//!
//! Split out of `contain.rs` when that file reached the 500-line limit (Rule
//! 3). The seam is the obvious one — this file is everything that only makes
//! sense on Windows, and `mod.rs` is the shape both platforms share. The
//! reasoning that governs all of it, including the assign-after-spawn window
//! this narrows and reports on, is in `mod.rs`.

use std::ptr::null;
use std::time::{Duration, Instant};

use portable_pty::Child;
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE};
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
    GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
};

use crate::log;

/// What a terminated tree is told to report. Nothing reads it — every path
/// that terminates a job has already marked the session as one we stopped,
/// and `Session::stop` reports those with no code at all — but a process
/// killed by us should not be able to masquerade as one that exited
/// cleanly if that ever changes.
const KILLED: u32 = 137;

pub struct Inner {
    job: HANDLE,
    /// The child's own process id, once there is one. Kept for the one
    /// question asked after the session has ended: what is still running
    /// that this child started (T16).
    child: u32,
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
            return Inner { job, child: 0 };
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
        Inner { job, child: 0 }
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
            }
            None => log(format_args!(
                "no handle for this session's child; what it starts will outlive it"
            )),
        }
        self.child = child.process_id().unwrap_or(0);
    }

    /// Live processes our child started that are not in our job.
    ///
    /// The parent id is enough to trust here because the caller still
    /// holds an open handle to the child, so its process id cannot have
    /// been handed to anybody else while this is being asked; and each
    /// candidate is checked against the job itself rather than assumed
    /// out of it.
    pub fn escaped(&self) -> Vec<u32> {
        if self.child == 0 || self.job.is_null() {
            return Vec::new();
        }
        // SAFETY: a snapshot of the process list, walked with the entry
        // size the API asks for and closed before returning. Nothing is
        // read unless the call succeeded.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Vec::new();
            }
            let mut entry: PROCESSENTRY32 = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32>() as u32;
            let mut found = Vec::new();
            let mut more = Process32First(snapshot, &mut entry);
            while more != 0 {
                let pid = entry.th32ProcessID;
                if entry.th32ParentProcessID == self.child && pid != self.child && self.outside(pid)
                {
                    found.push(pid);
                }
                more = Process32Next(snapshot, &mut entry);
            }
            CloseHandle(snapshot);
            found
        }
    }

    /// Whether `pid` is running and is not in this job.
    fn outside(&self, pid: u32) -> bool {
        // SAFETY: plain Win32 on a pid; the handle is closed before
        // returning and nothing is read unless the call succeeded.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code = 0u32;
            let running = GetExitCodeProcess(handle, &mut code) != 0 && code == STILL_ACTIVE as u32;
            let mut ours = 0i32;
            let asked = IsProcessInJob(handle, self.job, &mut ours);
            CloseHandle(handle);
            running && asked != 0 && ours == 0
        }
    }

    /// Nothing: there is no signal on Windows, and
    /// `GenerateConsoleCtrlEvent` needs a console this process does not
    /// have. The interrupt byte written into the PTY is the whole of the
    /// asking, and it has already been written.
    pub fn hangup(&self) {}

    pub fn force(&self) {
        if self.job.is_null() {
            return;
        }
        // SAFETY: our own job handle, still open.
        unsafe { TerminateJobObject(self.job, KILLED) };
    }

    pub fn settled(&self, within: Duration) {
        if self.job.is_null() {
            return;
        }
        let until = Instant::now() + within;
        loop {
            if self.running() == 0 {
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
