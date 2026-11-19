//! The unix half of containment: the child's own process group.
//!
//! Split out of `contain.rs` alongside the Windows half (Rule 3). There is
//! much less here on purpose: the PTY crate `setsid`s the child before it
//! execs, so the group exists because the child does, and `killpg` reaches
//! everything in it. The reasoning is in `mod.rs`.

use std::time::Duration;

use portable_pty::Child;

use crate::contain::Survivors;
use crate::log;

pub struct Inner {
    /// The child's own pid, which is also its process group, because the
    /// PTY crate makes the child a session leader before it execs.
    group: Option<i32>,
}

impl Inner {
    /// Nothing to set up: the group exists because the child is in it, and
    /// there is nothing to make before there is a child.
    pub fn ready() -> Inner {
        Inner { group: None }
    }

    pub fn take(&mut self, child: &(dyn Child + Send + Sync)) {
        self.group = child.process_id().map(|pid| pid as i32);
        if self.group.is_none() {
            log(format_args!(
                "no process id for this session's child; what it starts will outlive it"
            ));
        }
    }

    /// Always empty, and not a stub. A unix child is in the group from the
    /// moment it is forked — there is no window between creating it and
    /// containing it, so there is nothing here that could have got out of
    /// one. A deliberate `setsid` still escapes, and always will; that is a
    /// decision somebody made rather than a race, and finding it would want
    /// the process-tree walk this module refuses.
    pub fn escaped(&self) -> Survivors {
        Survivors::default()
    }

    pub fn hangup(&self) {
        self.signal(libc::SIGHUP);
    }

    /// The whole group, sparing nothing: see [`super::Hold::spare_apps`].
    pub fn force(&self, _spare_apps: bool) {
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

    pub fn is_process(pid: u32, _start: Option<u64>) -> bool {
        Self::alive(pid)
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
