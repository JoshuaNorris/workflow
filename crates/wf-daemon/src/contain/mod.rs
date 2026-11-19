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
//! **The window between `CreateProcess` and the assign (T16).** The race-free
//! placement is `PROC_THREAD_ATTRIBUTE_JOB_LIST`, which the PTY crate does not
//! expose and which we are not forking it for. So the window is not closed. It
//! is made as small as this code can make it, and made visible:
//!
//! * The job and its kill-on-close limit are set up **before the child is
//!   spawned** ([`Hold::ready`]), so the only thing left between
//!   `CreateProcess` returning and the child being in the job is the assign
//!   itself ([`Hold::take`]). Two kernel calls came out of the window; what is
//!   left is one, plus the PTY crate's own bookkeeping, which is not ours.
//! * What gets through it is no longer silent. A session that has been ended
//!   asks [`Hold::escaped`] what is still running that our child started and
//!   the job never held, and says so in the log. A microsecond race nobody can
//!   reproduce is still worth a line the day it happens — on Windows a
//!   survivor is also a directory that will not delete.
//!
//! **Unix has no window of this shape.** Containment there is the process
//! group, which a child inherits at `fork` rather than being put into
//! afterwards, so there is no moment at which a grandchild is outside it. The
//! only escape is a deliberate `setsid`, which is a decision rather than a
//! race, and no amount of ordering here would prevent it.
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

/// What a hold found still running after its tree was ended (T16).
///
/// Three answers, not two, because "the platform would not say" is not "there
/// is nothing there": an elevated or protected process refuses to be asked
/// whether it is in a job, and that is exactly the installer-shaped thing that
/// gets through the window and then holds a directory open.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Survivors {
    /// Running, started by the child, and the job never held it.
    pub escaped: Vec<u32>,
    /// Running, started by the child, and the platform would not say whether
    /// the job held it. Reported as loudly as an escapee, and separately, so
    /// nobody reads a refusal as an all-clear.
    pub unreadable: Vec<u32>,
}

impl Survivors {
    /// Whether the hold has nothing to report — which is the ordinary answer
    /// and the only one worth staying quiet about.
    pub fn is_empty(&self) -> bool {
        self.escaped.is_empty() && self.unreadable.is_empty()
    }
}

/// What the child and everything under it are held in.
pub struct Hold {
    inner: Inner,
    /// Set by the first `force`. What stops a second one reaching a process
    /// group whose number has since been handed to somebody else.
    spent: AtomicBool,
    /// Set when the session is being archived: its apps are to be left
    /// running. See [`Hold::spare_apps`].
    spare: AtomicBool,
}

impl Hold {
    /// Everything the platform can set up **before there is a child**: on
    /// Windows the job object and its kill-on-close limit, on unix nothing at
    /// all. Made first so that [`Hold::take`] is all that stands between
    /// `CreateProcess` returning and the child being contained (T16).
    pub fn ready() -> Hold {
        Hold {
            inner: Inner::ready(),
            spent: AtomicBool::new(false),
            spare: AtomicBool::new(false),
        }
    }

    /// **When this tree is ended, leave its apps running.**
    ///
    /// Asked for by archiving: the person is putting the conversation away,
    /// not the browser or the IDE the agent opened for them, and those are
    /// born into the session's job like everything else. On Windows, a process
    /// in the job with a visible window of its own, and whatever that process
    /// started, is let go of rather than ended; everything else in the job —
    /// the CLI's workers, shells and servers — goes as usual.
    ///
    /// Nothing on unix, where the whole group is still ended. An app opened
    /// there through the desktop (`open`, `xdg-open`) is started by the
    /// desktop rather than by the session and was never in the group.
    pub fn spare_apps(&self) {
        self.spare.store(true, Ordering::SeqCst);
    }

    /// Take hold of `child` and its descendants, as far as the platform
    /// allows. A failure is not fatal — the session still runs, and ending it
    /// still ends the child — but it is a guarantee lost, so it is logged
    /// rather than swallowed.
    ///
    /// **Called at the first moment there is a handle to take**, with nothing
    /// avoidable in front of it: every microsecond between the spawn and this
    /// is a microsecond in which a grandchild can be born outside the job.
    pub fn take(&mut self, child: &(dyn Child + Send + Sync)) {
        self.inner.take(child);
    }

    /// What the child started that the hold never held.
    ///
    /// Asked once, at the moment the child is reaped, by the thread that
    /// reaped it — the same moment the sweep happens, and for a related
    /// reason. The answer leans on the child's process id still meaning the
    /// child, and that is only certain while its handle is open, which the
    /// waiter's own `Child` keeps open until it has finished with it. Asked
    /// from anywhere later, the number could be a stranger's.
    ///
    /// It is asked on **every** ending, not only on the ones we caused: a
    /// session that finished by itself at three in the morning is exactly the
    /// one whose escapee nobody would otherwise hear about until the worktree
    /// refused to go away (T16).
    ///
    /// Empty on unix, where containment is inherited and there is no such
    /// window.
    ///
    /// **Not a kill list.** It is asked after the killing is over, and the
    /// answer goes in the log. Acting on it would be the process-tree walk
    /// the kill path must never have.
    pub fn escaped(&self) -> Survivors {
        self.inner.escaped()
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
            self.inner.force(self.spare.load(Ordering::SeqCst));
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

/// Whether the process a registry entry names is still there: running, and
/// the same one — started when the entry says, not some later program that was
/// handed the id. Without a start time, running is all that can be asked.
///
/// Only Windows checks the time: it is the one place the CLI writes a creation
/// time this can be compared with, and the one where ids come round fast.
pub fn is_process(pid: u32, start: Option<u64>) -> bool {
    Inner::is_process(pid, start)
}

/// Whether a process is still running. **Nothing in the daemon's own logic may
/// depend on this** — it exists so the containment test can ask about a
/// grandchild it never spawned itself, which is the only way to prove the
/// thing this module is for.
pub fn alive(pid: u32) -> bool {
    Inner::alive(pid)
}

#[cfg(windows)]
mod spare;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::Inner;

#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::Inner;
