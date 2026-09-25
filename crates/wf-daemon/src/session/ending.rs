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
            // **And say so if something got out** (T16). The tree has been
            // ended and has had its moment to go; anything the child started
            // that is still running now was never in the hold, which on
            // Windows means it was born in the microseconds between the spawn
            // and the assign. Nothing here acts on it — the process may be
            // somebody's editor by now — but a leaked process and the
            // directory it is sitting in should not be the first anyone hears
            // of it.
            let escaped = hold.escaped();
            if !escaped.is_empty() {
                crate::log(format_args!(
                    "session {} left {:?} running outside its job; \
                     what it is holding open will not go away",
                    self.id.0, escaped
                ));
            }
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

    /// End everything in the hold. The waiter calls this as it reaps, and
    /// `Drop` calls it for a child that is still running.
    pub(super) fn sweep(&self) {
        if let Some(hold) = self.hold() {
            hold.force();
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
        *self.screen.lock().expect("screen lock") = Screen::new(2, 1);
        // Closed rather than taken away: the thread that owns the writer may
        // be inside a write this very moment, and taking a lock it holds is
        // how the old shape could stall whoever was letting go. It drops the
        // writer itself once that write comes back.
        self.writer.close();
        *self.master.lock().expect("master lock") = None;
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
