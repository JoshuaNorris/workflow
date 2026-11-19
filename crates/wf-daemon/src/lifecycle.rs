//! Ending sessions, and letting go of what the ended ones still hold.
//!
//! Three verbs, one subject. **Ending** is asked before it is made to happen
//! and takes a moment per session, so it is done to several at once rather
//! than one after another. **Letting go** is for sessions that have already
//! ended and that nobody has read for a long time: the row stays, what it
//! exited with stays, and the terminal behind it is handed back. And
//! **shutdown** is both at once, for a daemon on its way out.
//!
//! The one rule that is easy to get wrong and expensive to get wrong: none of
//! this may happen while the map of sessions is locked. Closing a
//! pseudoconsole waits for its console host to drain and exit, and ending a
//! session waits out the grace — so a sweep that held the lock would stop
//! every client of every session for as long as it took.

use std::sync::Arc;
use std::time::Duration;

use wf_core::proto::EntityId;

use crate::daemon::Daemon;
use crate::session::Session;

impl Daemon {
    /// End every session. Their children go with them, and so do the files
    /// they were launched with — a daemon stopping should leave nothing of ours
    /// behind, and the exit callbacks that would have tidied up do not reliably
    /// run before the process is gone.
    ///
    /// **And the terminals, explicitly, rather than by refcount** (T27).
    /// Dropping the last reference to a session closes its pseudoconsole, but
    /// an attached client holds a reference of its own — so a session stopped
    /// with somebody still watching keeps the pseudoconsole, and on Windows a
    /// pseudoconsole is a console host *process*, which then outlives the
    /// daemon that made it. Measured in `tests/harness`: console hosts still
    /// running after the test process had exited. Letting go on this thread is
    /// the only way to promise it happened before we are gone.
    pub fn shutdown(&self) {
        let ours: Vec<EntityId> = self
            .sessions
            .lock()
            .expect("sessions lock")
            .keys()
            .copied()
            .collect();
        for id in ours {
            self.retire_agent(id);
        }
        let sessions: Vec<Arc<Session>> = self
            .sessions
            .lock()
            .expect("sessions lock")
            .drain()
            .map(|(_, session)| session)
            .collect();
        stop_together(&sessions);
        // After the stop, never before: letting go takes the terminal away,
        // and the interrupt that asks a child to end politely has to be able
        // to reach it.
        for session in &sessions {
            session.let_go();
        }
    }

    /// End these sessions, and stop listening for anything they might still
    /// say.
    ///
    /// Each is asked before it is made to, and the asking takes a moment; done
    /// one after another, putting a worktree with four sessions in it away
    /// would take four of those moments.
    pub(crate) fn end_sessions(&self, ids: &[EntityId]) {
        self.end(ids, false);
    }

    /// End these sessions the way [`Daemon::end_sessions`] does, but leave
    /// running the apps they opened — a browser, an IDE — rather than ending
    /// them with the rest of the tree. What archiving does: the conversation
    /// is put away, not the window the person is still using.
    pub(crate) fn end_sessions_keeping_apps(&self, ids: &[EntityId]) {
        self.end(ids, true);
    }

    fn end(&self, ids: &[EntityId], keep_apps: bool) {
        // Stopped rather than merely dropped: an attached client holds a
        // reference of its own, and waiting for it to notice is waiting.
        let ending: Vec<Arc<Session>> = {
            let mut sessions = self.sessions.lock().expect("sessions lock");
            ids.iter().filter_map(|id| sessions.remove(id)).collect()
        };
        if keep_apps {
            for session in &ending {
                session.spare_apps();
            }
        }
        stop_together(&ending);
        for &id in ids {
            self.forget_agent(id);
            self.remove_entity(id);
        }
    }

    /// Let go of what finished sessions nobody is watching are still holding
    /// (see [`crate::reap`]). Answers with the ones it let go of.
    ///
    /// A live session is never touched, however long it has been alone: an
    /// agent working unattended is the normal case here, not a leak.
    ///
    /// **Chosen under the lock, released outside it.** Letting go closes a
    /// pseudoconsole, which blocks until its console host has drained and
    /// exited; doing that with the map locked would stop every other session's
    /// input, output and attach for as long as the sweep took.
    pub fn let_go_of_idle(&self, after: Duration) -> Vec<EntityId> {
        let idle: Vec<(EntityId, Arc<Session>)> = {
            let sessions = self.sessions.lock().expect("sessions lock");
            sessions
                .iter()
                .filter(|(_, session)| {
                    session.holding()
                        && session.exit().is_some()
                        && !session.watched()
                        && session.alone_for() >= after
                })
                .map(|(id, session)| (*id, Arc::clone(session)))
                .collect()
        };
        for (_, session) in &idle {
            session.let_go();
        }
        idle.into_iter().map(|(id, _)| id).collect()
    }
}

/// Ask all of these to end, at the same time, and wait until they have.
fn stop_together(sessions: &[Arc<Session>]) {
    match sessions {
        [] => {}
        [only] => only.stop(),
        many => std::thread::scope(|threads| {
            for session in many {
                threads.spawn(|| session.stop());
            }
        }),
    }
}
