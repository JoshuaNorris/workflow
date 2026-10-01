//! Hearing from a supervised session, and what that moves.
//!
//! Five ways in and one thing they all touch: a hook posted by the CLI, the
//! progress signal scanned out of the screen, a client reading a row, the
//! child exiting, and the timer for the two facts that are defined by nothing
//! happening. Each asks the status machine a typed question and broadcasts the
//! answer if it moved.
//!
//! **The machine has no clock and no screen**, by design, so anything that
//! needs one is decided here and crosses the seam as a fact rather than as a
//! measurement.

use std::time::{Duration, Instant};

use wf_agent::hooks::HookEvent;
use wf_core::proto::{EntityId, Event};

use crate::daemon::{Daemon, EXITED};

/// How long a session's screen may show nothing before the row stops claiming
/// it is working (T18).
///
/// A minute is chosen against how the CLI behaves rather than by feel: a turn
/// in flight redraws its own spinner several times a second, with an elapsed
/// count in it, and keeps doing so through a long tool call. A session marked
/// as working that has sent nothing for a whole minute has stopped working.
///
/// [`Daemon::with_silence`](crate::Daemon::with_silence) shortens it, which is
/// what makes a test about a minute take a moment. A value on the daemon
/// rather than an environment variable, because two daemons share a process in
/// the tests and one of them shortening a minute for the other is a flake
/// nobody would find.
pub const SILENCE: Duration = Duration::from_secs(60);

impl Daemon {
    /// Whether this session is one we are supervising — which decides what
    /// starting it again means.
    pub(crate) fn knows_agent(&self, id: EntityId) -> bool {
        self.agents.lock().expect("agents lock").contains_key(&id)
    }

    /// What this session's status machine says right now, and `None` for a
    /// session nothing supervises.
    ///
    /// The row says the same thing a moment later, so this is not for deciding
    /// anything — it is for **telling apart the ways a row can fail to move**,
    /// which from outside all look identical. `None` means the signal had
    /// nowhere to go; a status that differs from the row means the machine
    /// moved and the change did not arrive; the same status as the row means
    /// the machine was never told. Three answers where there was one, and the
    /// day that cost is written up on [`Daemon::progress`].
    pub fn supervised_status(&self, id: EntityId) -> Option<&'static str> {
        self.agents
            .lock()
            .expect("agents lock")
            .get(&id)
            .map(|agent| agent.machine.status())
    }

    /// A report from an agent.
    pub fn on_hook(&self, id: EntityId, event: HookEvent) {
        let now = Instant::now();
        let next = {
            let mut agents = self.agents.lock().expect("agents lock");
            let Some(agent) = agents.get_mut(&id) else {
                return;
            };
            agent
                .machine
                .on(&event, now)
                .then(|| agent.machine.status())
        };
        if let Some(status) = next {
            self.set_status(id, status);
        }
    }

    /// The child said whether it is busy. Only a supervised session cares.
    ///
    /// **A signal with no agent to give it to is said out loud rather than
    /// dropped.** For a plain shell that is the ordinary answer and the line
    /// is a curiosity; for a row that *is* an agent it is a bug, and it was
    /// one — registration used to happen after the session, so the first thing
    /// a fast child said arrived before the map knew the row, and a signal
    /// that is sent once was gone (see [`Daemon::start_agent_with`]). The
    /// silence is what made that cost a day: there is no channel and no queue
    /// behind this, so a line here is the only trace such a loss can leave.
    pub(crate) fn progress(&self, id: EntityId, busy: bool) {
        let now = Instant::now();
        let next = {
            let mut agents = self.agents.lock().expect("agents lock");
            let Some(agent) = agents.get_mut(&id) else {
                crate::log(format_args!(
                    "session {} says it is {}, and nothing here knows it as an agent, so no \
                     row moves. Ordinary for a plain shell; for an agent it means this was \
                     reached before it was registered, and a progress signal is sent once",
                    id.0,
                    if busy { "busy" } else { "idle" },
                ));
                return;
            };
            agent
                .machine
                .progress(busy, now)
                .then(|| agent.machine.status())
        };
        if let Some(status) = next {
            self.set_status(id, status);
        }
    }

    /// The child is gone. The other half of what a session says about itself,
    /// and the only one that is final.
    ///
    /// **It lives here rather than beside the row it changes** because it is
    /// the same question as [`Daemon::progress`] — the two are the two arms of
    /// one `match` on what a session reported — and because the first thing it
    /// does is move a status machine, which is this file's whole subject.
    pub(crate) fn exited(&self, id: EntityId, code: Option<i32>) {
        // **Tell the machine first.** Everything else that can move a row —
        // a hook still in the queue, a progress byte still in the pipe, someone
        // attaching to read the last screen, the timer coming round — is
        // refused once it knows, and every one of those would otherwise repaint
        // a dead session as working, finished or read.
        //
        // A machine that is not here to be told is therefore worth a line: the
        // reader is still draining behind the waiter, and a progress byte out
        // of that buffer, handed to a machine that never heard this, repaints
        // a dead row as running.
        if let Some(agent) = self.agents.lock().expect("agents lock").get_mut(&id) {
            agent.machine.exited();
        } else {
            crate::log(format_args!(
                "session {} exited with no status machine to tell. Ordinary for a plain \
                 shell; for an agent it means nothing refuses what its output says next",
                id.0
            ));
        }
        // The row stays — its last screen is worth reading — and so does what
        // we know about it, because the conversation can still be picked up
        // again. What goes is the hook channel: the file it was launched with,
        // and the token that would have let anything report on it.
        self.retire_agent(id);
        self.set_status(id, EXITED);
        self.announce(Event::Exited { session: id, code });
    }

    /// Someone is looking at this session, so "finished" stops being news.
    pub fn seen(&self, id: EntityId) {
        let next = {
            let mut agents = self.agents.lock().expect("agents lock");
            let Some(agent) = agents.get_mut(&id) else {
                return;
            };
            agent.machine.seen().then(|| agent.machine.status())
        };
        if let Some(status) = next {
            self.set_status(id, status);
        }
    }

    /// Look in on every agent. Called on a timer, for the two things that are
    /// defined by nothing happening: a `Stop` held long enough that the
    /// subagents it waits on are plainly not coming back, and a session marked
    /// as working whose screen has shown nothing at all (T18).
    ///
    /// **Which sessions have gone quiet is decided here rather than in the
    /// status machine**, because it is the only question in the machine that
    /// needs a clock and a screen, and the machine has neither by design. What
    /// crosses the seam is still a typed fact: this one went quiet.
    ///
    /// **The long way round, on purpose, and here is the why.** The ids are
    /// copied out, the silences are read with nothing locked, and only then is
    /// the map taken for writing. Written the short way — one pass, asking
    /// `session` inside the loop — it would hold `agents` across a look into
    /// `sessions`, and that nesting is forbidden: the one nesting that exists
    /// in this tree runs the other way round, because a launch registers an
    /// agent while the sessions map is held (see
    /// [`Daemon::start_agent_with`], and the test that pins that window shut
    /// by holding the same map). Both orders at once is a deadlock on a
    /// `std::sync::Mutex`, which has no timeout — so `cargo test` would stop
    /// dead with no output and nothing to read, which is T23's whole
    /// complaint. Nothing else in the crate nests these two, and nothing else
    /// may.
    ///
    /// The same pass also has to tolerate **an agent that has no session
    /// yet**: registration now happens while the session is still being built,
    /// so a few instructions exist in which this map knows an id and
    /// [`Daemon::session`] does not. Asking for the session and skipping what
    /// has none is what makes that a non-event.
    pub fn tick(&self) {
        let now = Instant::now();
        let silence = self.silence();
        let quiet: Vec<EntityId> = {
            let agents = self.agents.lock().expect("agents lock");
            agents.keys().copied().collect()
        };
        let quiet: Vec<EntityId> = quiet
            .into_iter()
            .filter(|id| {
                self.session(*id)
                    .is_some_and(|session| session.silent_for() >= silence)
            })
            .collect();

        let changed: Vec<(EntityId, &'static str)> = {
            let mut agents = self.agents.lock().expect("agents lock");
            agents
                .iter_mut()
                .filter_map(|(id, agent)| {
                    let mut moved = agent.machine.tick(now);
                    if quiet.contains(id) {
                        moved |= agent.machine.quiet();
                    }
                    moved.then(|| (*id, agent.machine.status()))
                })
                .collect()
        };
        for (id, status) in changed {
            self.set_status(id, status);
        }
    }
}
