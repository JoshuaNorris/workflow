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
//! The plan's race-free placement is `PROC_THREAD_ATTRIBUTE_JOB_LIST` at
//! creation, which needs a fork of the PTY crate. This is the cheap version it
//! said to start with: a child that forks in the microseconds before the assign
//! escapes. Measured against the cost of carrying a fork, that is the right
//! trade until something is seen escaping.
//!
//! **Unix: the process group.** The PTY crate already `setsid`s the child, so
//! the child is a session and group leader and its own descendants share its
//! group unless they go out of their way. `killpg` reaches all of them.
//!
//! **There is no process-tree walk here and there must not be one.** Nebula
//! parses `ps -axo pid=,ppid=,pgid=,stat=` before every kill and treats a
//! failed `ps` as "busy". The kernel already knows the answer to the only
//! question being asked.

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
}

impl Hold {
    /// Take hold of `child` and its descendants, as far as the platform
    /// allows. A failure here is not fatal and is not reported: the session
    /// still runs, and ending it still ends the child — what is lost is the
    /// guarantee about its children, which is worth a line in the log and not
    /// a refusal to start.
    pub fn around(child: &(dyn Child + Send + Sync)) -> Hold {
        Hold {
            inner: Inner::around(child),
        }
    }

    /// Ask, as firmly as the platform can ask: `SIGHUP` to the group on unix.
    /// Windows has nothing between a byte in the terminal and the axe, so
    /// there this does nothing and the wait that follows it is the whole of
    /// the politeness.
    pub fn hangup(&self) {
        self.inner.hangup();
    }

    /// End the child and everything under it, now.
    pub fn force(&self) {
        self.inner.force();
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

    use portable_pty::Child;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, STILL_ACTIVE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// What a terminated tree reports. Not 0, so nothing reads it as a clean
    /// finish, and not 1, which is an ordinary program's ordinary failure —
    /// but see `Session::stop`, which reports "just gone" rather than a number
    /// for anything it ended itself.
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
                return Inner { job };
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: the structure and its size agree, and the class is the
            // one that structure belongs to.
            unsafe {
                SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&raw const limits).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
            if let Some(handle) = child.as_raw_handle() {
                // SAFETY: the child's handle is owned by the child, which
                // outlives this call.
                unsafe { AssignProcessToJobObject(job, handle as HANDLE) };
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
    use portable_pty::Child;

    pub struct Inner {
        /// The child's own pid, which is also its process group, because the
        /// PTY crate makes the child a session leader before it execs.
        group: Option<i32>,
    }

    impl Inner {
        pub fn around(child: &(dyn Child + Send + Sync)) -> Inner {
            Inner {
                group: child.process_id().map(|pid| pid as i32),
            }
        }

        pub fn hangup(&self) {
            self.signal(libc::SIGHUP);
        }

        pub fn force(&self) {
            self.signal(libc::SIGKILL);
        }

        fn signal(&self, signal: i32) {
            let Some(group) = self.group else { return };
            // SAFETY: a signal to a process group id, touching no memory of
            // ours. The caller has established that the child has not been
            // reaped, so the id is still the group we made.
            unsafe { libc::killpg(group, signal) };
        }

        pub fn alive(pid: u32) -> bool {
            // SAFETY: signal 0 delivers nothing and only asks whether the
            // process is there.
            unsafe { libc::kill(pid as i32, 0) == 0 }
        }
    }
}
