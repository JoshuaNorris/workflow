//! What a session's processes are held in, and how they are let go (L1 D6).
//!
//! An agent CLI is a node process that fans out into workers, shells and MCP
//! servers, and ending only the child we spawned leaves all of them running —
//! invisibly, since the row is gone. On Windows it is worse than untidy: a live
//! process's working directory cannot be removed at all, so one leaked
//! grandchild is a worktree that will not go away.
//!
//! **Windows: one job object per session**, created with
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` and the child assigned to it
//! immediately after spawn. Everything the child starts is born into the job
//! with it, and one kernel call ends the lot. Closing the handle does the same,
//! which is the part worth having: a daemon that is killed outright, or panics,
//! takes its sessions' process trees with it rather than orphaning them.
//!
//! The plan's race-free placement is `PROC_THREAD_ATTRIBUTE_JOB_LIST`, which
//! needs a fork of the PTY crate. This is the cheap version it said to start
//! with: a child that forks in the microseconds before the assign escapes.
//! Measured against the cost of carrying a fork, that is the right trade until
//! something is seen escaping — and a failed assign now says so in the log
//! rather than pretending to a containment we do not have.
//!
//! **Unix: the process group.** The PTY crate already `setsid`s the child, so
//! the child is a session and group leader and its own descendants share its
//! group unless they go out of their way. `killpg` reaches all of them.
//!
//! **A hold is spent once, and never after the child has been reaped.** On unix
//! the group is named by the child's own pid, and a pid that has been waited
//! for can be reissued to somebody else — including to another of our sessions,
//! which `setsid`s itself into a group of that same number. Signalling a group
//! minutes after its leader was reaped is therefore a way to kill a stranger.
//! So the sweep happens at the one safe moment, in the waiter thread that did
//! the reaping, and the hold refuses to fire twice.
//!
//! **There is no process-tree walk here and there must not be one.** Nebula
//! parses `ps -axo pid=,ppid=,pgid=,stat=` before every kill and treats a
//! failed `ps` as "busy". The kernel already knows the answer to the only
//! question being asked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use portable_pty::Child;

/// How long a session gets to end on its own before it is made to.
///
/// `WORKFLOW_GRACE_MS` shortens it, which is what makes a test about
/// containment take a second rather than several. There is no floor: a test
/// that wants the forceful path immediately is asking a fair question.
pub fn grace() -> Duration {
    match std::env::var("WORKFLOW_GRACE_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        Some(ms) => Duration::from_millis(ms),
        None => Duration::from_millis(1500),
    }
}

/// How much of the grace the interrupt gets on its own, before the hangup.
pub fn soft(grace: Duration) -> Duration {
    grace / 5
}

/// What the child and everything under it are held in.
pub struct Hold {
    inner: Inner,
    /// Set by the first `force`. What stops a second one reaching a process
    /// group whose number has since been handed to somebody else.
    spent: AtomicBool,
}

impl Hold {
    /// Take hold of `child` and its descendants, as far as the platform
    /// allows. A failure is not fatal — the session still runs, and ending it
    /// still ends the child — but it is a guarantee lost, so it is logged
    /// rather than swallowed.
    pub fn around(child: &(dyn Child + Send + Sync)) -> Hold {
        Hold {
            inner: Inner::around(child),
            spent: AtomicBool::new(false),
        }
    }

    /// Ask, as firmly as the platform can ask: `SIGHUP` to the group on unix.
    /// Windows has nothing between a byte in the terminal and the axe, so
    /// there this does nothing and the wait that follows it is the whole of
    /// the politeness.
    pub fn hangup(&self) {
        if !self.spent.load(Ordering::SeqCst) {
            self.inner.hangup();
        }
    }

    /// End the child and everything under it, now. The first call does it; a
    /// later one is refused, because by then the group may not be ours.
    pub fn force(&self) {
        if !self.spent.swap(true, Ordering::SeqCst) {
            self.inner.force();
        }
    }

    /// Wait, up to `within`, until nothing is left running in the hold.
    ///
    /// Ending a tree is not synchronous: `TerminateJobObject` returns as soon
    /// as it has asked, and the processes in it die shortly afterwards. That
    /// gap is the difference between putting a worktree away and being told
    /// its directory is in use, so whoever is about to touch the directory
    /// waits here first. Unix needs no equivalent: nothing there holds a
    /// directory open against `rm`.
    pub fn settled(&self, within: Duration) {
        self.inner.settled(within);
    }
}

/// Whether a process is still running. **Nothing in the daemon's own logic may
/// depend on this** — it exists so the containment test can ask about a
/// grandchild it never spawned itself, which is the only way to prove the
/// thing this module is for.
pub fn alive(pid: u32) -> bool {
    Inner::alive(pid)
}

#[cfg(windows)]
use windows::Inner;
#[cfg(windows)]
mod windows {
    use std::ptr::null;
    use std::time::{Duration, Instant};

    use portable_pty::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, STILL_ACTIVE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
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
    }

    // SAFETY: a job handle is a kernel handle, not bound to a thread, and
    // every use of it below is one call that takes it by value.
    unsafe impl Send for Inner {}
    unsafe impl Sync for Inner {}

    impl Inner {
        pub fn around(child: &(dyn Child + Send + Sync)) -> Inner {
            // SAFETY: an unnamed job with default security; the handle is
            // checked for null before anything is done with it, and it is
            // closed in `Drop`.
            let job = unsafe { CreateJobObjectW(null(), null()) };
            if job.is_null() {
                log(format_args!(
                    "no job object for this session ({}); what it starts will outlive it",
                    std::io::Error::last_os_error()
                ));
                return Inner { job };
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
            match child.as_raw_handle() {
                // SAFETY: the child's handle is owned by the child, which
                // outlives this call.
                Some(handle) => {
                    if unsafe { AssignProcessToJobObject(job, handle as HANDLE) } == 0 {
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
            Inner { job }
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
}

#[cfg(unix)]
use unix::Inner;
#[cfg(unix)]
mod unix {
    use std::time::Duration;

    use portable_pty::Child;

    use crate::log;

    pub struct Inner {
        /// The child's own pid, which is also its process group, because the
        /// PTY crate makes the child a session leader before it execs.
        group: Option<i32>,
    }

    impl Inner {
        pub fn around(child: &(dyn Child + Send + Sync)) -> Inner {
            let group = child.process_id().map(|pid| pid as i32);
            if group.is_none() {
                log(format_args!(
                    "no process id for this session's child; what it starts will outlive it"
                ));
            }
            Inner { group }
        }

        pub fn hangup(&self) {
            self.signal(libc::SIGHUP);
        }

        pub fn force(&self) {
            self.signal(libc::SIGKILL);
        }

        /// Nothing to wait for: a unix process holds no directory open against
        /// `rm`, which is the only reason anyone waits.
        pub fn settled(&self, _within: Duration) {}

        fn signal(&self, signal: i32) {
            let Some(group) = self.group else { return };
            // SAFETY: a signal to a process group id, touching no memory of
            // ours. The hold refuses to fire after the child has been reaped,
            // which is what keeps this from reaching a group that has since
            // been given our old pid.
            unsafe { libc::killpg(group, signal) };
        }

        pub fn alive(pid: u32) -> bool {
            // SAFETY: signal 0 delivers nothing and only asks whether the
            // process is there.
            if unsafe { libc::kill(pid as i32, 0) } != 0 {
                return false;
            }
            // A zombie answers signal 0 as though it were running, and a
            // grandchild reparented to a PID 1 that does not reap stays one
            // for ever — which would hang a test that waits for it to go.
            // Linux can be asked directly; elsewhere, take the signal's word.
            !zombie(pid)
        }
    }

    /// Whether this process has exited and is only waiting to be collected.
    #[cfg(target_os = "linux")]
    fn zombie(pid: u32) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        // `pid (comm) state …`, and the command can contain anything at all,
        // including spaces and brackets — so the state is the field after the
        // *last* closing bracket.
        stat.rsplit_once(')')
            .map(|(_, rest)| rest.trim_start().starts_with('Z'))
            .unwrap_or(false)
    }

    #[cfg(not(target_os = "linux"))]
    fn zombie(_pid: u32) -> bool {
        false
    }
}
