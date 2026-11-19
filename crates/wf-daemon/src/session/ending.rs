//! How a session ends, and what it gives back when it has.
//!
//! A child module rather than a longer file, and the cut is where the
//! reasoning changes: everything in the parent is about a session doing its
//! job, and everything here is about it stopping. The two halves share the
//! private fields, which is exactly what a child module is for.
//!
//! The rule that governs all of it is in [`crate::contain`]: what a session
//! started is swept at the moment its child is reaped, by the thread that
//! reaped it, and never afterwards.

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use wf_screen::Screen;

use crate::contain::{self, Hold};

use super::Session;

impl Session {
    /// Ask the child to end, and end it if it will not — it and everything it
    /// started (L1 D6).
    ///
    /// The escalation is the portable one, because there is no `SIGTERM` on
    /// Windows: the interrupt byte into the terminal, a moment to act on it,
    /// a hangup to the process group where there is one, the rest of the
    /// grace, then the axe. An agent gets that moment to write out what it was
    /// doing; a shell sitting at a prompt ignores all of it and is killed,
    /// which costs the grace and nothing else.
    ///
    /// Blocking, for up to the grace. Every caller is on a thread that may
    /// block, and a caller that did not wait would be back to killing outright.
    ///
    /// **What it does not block on is the writer.** The interrupt goes into
    /// the urgent lane and this returns to its clock at once: a child with a
    /// megabyte of paste queued for it, which it is not reading, would
    /// otherwise make ending it wait for the one thing that is not happening.
    /// If the interrupt never reaches the child, the hangup and the axe follow
    /// on the same schedule they always did.
    pub fn stop(&self) {
        let grace = contain::grace();
        if self.exit().is_none() {
            // Recorded before the first thing that could end it, and only
            // then: a session that had already exited on its own keeps the
            // code it exited with, whoever asks about it afterwards.
            self.stopped.store(true, Ordering::SeqCst);
            let soft = contain::soft(grace);
            self.writer.urgent(&[0x03]);
            if !self.gone_within(soft) {
                if let Some(hold) = self.hold() {
                    hold.hangup();
                }
                if !self.gone_within(grace.saturating_sub(soft)) {
                    self.cut();
                }
            }
        }
        // **The child going is not the end of it.** An agent CLI fans out into
        // workers, shells and MCP servers, and a polite exit does not take
        // them with it — nor does an interrupt, which a backgrounded child is
        // entitled to ignore and does. That sweep belongs to the waiter thread,
        // which is the one place it is safe to make; what is left to do here is
        // wait for it to have finished, because whoever called this is quite
        // likely about to delete the directory those processes are sitting in.
        self.gone_within(grace);
        if let Some(hold) = self.hold() {
            hold.settled(grace);
        }
    }

    /// When this session is ended, leave the apps it opened running (see
    /// [`Hold::spare_apps`]). Asked before [`Session::stop`], by archiving.
    pub fn spare_apps(&self) {
        if let Some(hold) = self.hold() {
            hold.spare_apps();
        }
    }

    /// End the direct child, with nothing asked first.
    ///
    /// The one process we are certain of, which matters most in the case where
    /// we could take no hold at all: the log said so at spawn, and this is
    /// still better than nothing. What the child started goes when the waiter
    /// reaps it.
    fn cut(&self) {
        if let Some(killer) = self.killer.lock().expect("killer lock").as_mut() {
            let _ = killer.kill();
        }
    }

    /// End everything in the hold, and say what got away from it.
    ///
    /// The waiter calls this as it reaps, and `Drop` calls it for a child that
    /// is still running. **Every ending comes through here** — the ones we
    /// caused and the ones the agent chose — which is why the escapee check
    /// lives here rather than in [`Session::stop`]. A session that finished by
    /// itself overnight and left something behind is precisely the case that
    /// would otherwise be found the next morning, by a worktree that will not
    /// delete, with nothing in the log about it.
    ///
    /// Nothing acts on the answer: what got out may be somebody's editor by
    /// now. It is a line in the log, which is the difference between a leak
    /// and a mystery (T16).
    pub(super) fn sweep(&self) {
        let Some(hold) = self.hold() else { return };
        hold.force();
        // Asked here, and here only, because the answer rests on this
        // session's child process id still meaning this session's child —
        // true while its handle is open, which the waiter's own `Child` keeps
        // open across this call. No wait for the tree to settle first: what
        // the job holds is dying and reports as held, and what escaped was
        // never in the job to be killed.
        let left = hold.escaped();
        if !left.escaped.is_empty() {
            // Read the list as processes, not as leaks: on Windows anything
            // `cmd`-shaped that got out is named together with the console host
            // Windows gave it, so a single escaped shell shows up here as two
            // ids and is one thing that got away, not two.
            crate::log(format_args!(
                "session {} left {:?} running outside its job; what they are holding open \
                 will not go away (a cmd-shaped escapee is listed with its console host)",
                self.id.0, left.escaped
            ));
        }
        if !left.unreadable.is_empty() {
            crate::log(format_args!(
                "session {} started {:?}, which are still running and will not say whether \
                 they were contained; treat them as loose",
                self.id.0, left.unreadable
            ));
        }
    }

    /// The hold, without keeping the lock: waiting on a tree to die must not
    /// hold a lock that the thread doing the killing needs.
    fn hold(&self) -> Option<Arc<Hold>> {
        self.hold.lock().expect("hold lock").clone()
    }

    /// Whether the child has gone within `how_long`. Polled rather than
    /// waited on: the waiter thread owns the child, and what it records is the
    /// one answer both of us trust.
    fn gone_within(&self, how_long: Duration) -> bool {
        let until = Instant::now() + how_long;
        while Instant::now() < until {
            if self.exit().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.exit().is_some()
    }

    /// Whether anyone is being sent this session's screen.
    pub fn watched(&self) -> bool {
        self.watchers.load(Ordering::SeqCst) > 0
    }

    /// How long since the last client stopped watching — or since it started,
    /// if nobody ever has.
    pub fn alone_for(&self) -> Duration {
        self.alone_since.lock().expect("alone since").elapsed()
    }

    /// Whether this session still holds a terminal.
    pub fn holding(&self) -> bool {
        self.master.lock().expect("master lock").is_some()
    }

    /// Let go of everything a finished session is still holding: its screen,
    /// its scrollback, and the pseudoconsole behind them — which on Windows is
    /// a console host process of its own, not just memory.
    ///
    /// **The row stays**, and so does everything that makes it useful: what it
    /// exited with, and, for an agent, the conversation, so it can still be
    /// picked up again. What goes is what nobody can read any more anyway. A
    /// client attaching afterwards is not refused; it gets an empty screen and
    /// the border that says the session has exited, which is the honest
    /// picture of a session whose output nobody kept.
    pub fn let_go(&self) {
        // **Taken out under the screen's lock; closed with nothing held.**
        // Those are two separate rules and both of them matter.
        //
        // Under the lock, because the reader asks whether the terminal is
        // still ours under that same lock (see [`Session::output`]) and the
        // pairing is the whole of what makes the handing back clean. Done as
        // two steps, a chunk the reader drained a moment before this ran
        // lands in the blank screen after it was blanked but before the
        // terminal was gone, and whoever attaches next reads a dead child's
        // last line.
        //
        // With nothing held for the close, because dropping the master closes
        // the pseudoconsole, and that waits for its console host to drain and
        // exit — the rule this module, [`crate::lifecycle`] and
        // [`crate::reap`] are all built around. The only thread that can
        // drain it is the reader, and the reader's first act is to take the
        // screen lock. Closed while this held that lock, the two would wait
        // on each other for ever, and every `grid` and `resize` that arrived
        // afterwards would join them — on the daemon's single runtime thread.
        // So the lock buys the swap and nothing else.
        let released = {
            let mut screen = self.screen.lock().expect("screen lock");
            // The terminal first and the screen second, so that there is no
            // way for this to stop half-way and leave a blanked screen with
            // `holding` still answering yes. Neither line can block: a `take`
            // is a pointer move, and the only thing that could panic between
            // them is the master lock being poisoned — which takes the screen
            // lock with it, this being the one place a second lock is held
            // under it. That is accepted rather than guarded: the master lock
            // is only ever held to ask `is_some`, to `take`, and across one
            // resize call, so a poisoned one means something has gone far
            // more wrong than a stale screen.
            let released = self.master.lock().expect("master lock").take();
            *screen = Screen::new(2, 1);
            released
        };
        // Closed rather than taken away: the thread that owns the writer may
        // be inside a write this very moment, and taking a lock it holds is
        // how the old shape could stall whoever was letting go. It drops the
        // writer itself once that write comes back.
        self.writer.close();
        // The close, with the screen lock let go of — see above.
        drop(released);
        // The child's handle and, on Windows, the job's. Two kernel handles is
        // not much, but "memory is flat overnight" ought to mean that what is
        // held does not climb with the number of sessions that have ended.
        // Safe to drop: the waiter swept when it reaped, so the job is empty
        // and closing it kills nothing.
        *self.killer.lock().expect("killer lock") = None;
        *self.hold.lock().expect("hold lock") = None;
        self.bump();
    }
}

/// Someone is watching a session's screen, for as long as this is held.
///
/// A guard rather than a pair of calls because the watching stops in three
/// ways — a detach, a client going away, and a task being cancelled — and only
/// one of them passes through anything that could remember to say so.
pub struct Watching(Arc<Session>);

impl Watching {
    pub fn on(session: Arc<Session>) -> Watching {
        session.watchers.fetch_add(1, Ordering::SeqCst);
        Watching(session)
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        if self.0.watchers.fetch_sub(1, Ordering::SeqCst) == 1 {
            *self.0.alone_since.lock().expect("alone since") = Instant::now();
        }
    }
}

impl Drop for Session {
    /// A session does not outlive the daemon: sessions survive the UI closing,
    /// not the daemon dying (overview, Josh's answer 2). Nor do its
    /// descendants — the hold going with it is what ends those.
    fn drop(&mut self) {
        // Only for a child that is still running. One that has gone was swept
        // by its waiter at the moment of reaping, and a second sweep from here
        // — which can be minutes later, because an attached client holds a
        // reference of its own — could reach a process group that is no longer
        // ours. The hold refuses it anyway; this is the reason it has to.
        if self.exit().is_some() {
            return;
        }
        self.stopped.store(true, Ordering::SeqCst);
        if let Ok(killer) = self.killer.get_mut() {
            if let Some(killer) = killer.as_mut() {
                let _ = killer.kill();
            }
        }
        if let Ok(hold) = self.hold.get_mut() {
            if let Some(hold) = hold.as_ref() {
                hold.force();
            }
        }
    }
}
