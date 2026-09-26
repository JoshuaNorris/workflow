//! Hearing from a supervised session, and what that moves.
//!
//! Four ways in and one thing they all touch: a hook posted by the CLI, the
//! progress signal scanned out of the screen, a client reading a row, and the
//! timer for the two facts that are defined by nothing happening. Each asks
//! the status machine a typed question and broadcasts the answer if it moved.
//!
//! **The machine has no clock and no screen**, by design, so anything that
//! needs one is decided here and crosses the seam as a fact rather than as a
//! measurement.

use std::time::{Duration, Instant};

use wf_agent::hooks::HookEvent;
use wf_core::proto::EntityId;

use crate::daemon::Daemon;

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
    pub(crate) fn progress(&self, id: EntityId, busy: bool) {
        let now = Instant::now();
        let next = {
            let mut agents = self.agents.lock().expect("agents lock");
            let Some(agent) = agents.get_mut(&id) else {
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
    /// The silences are read before the agents are locked for writing, so a
    /// session's own lock is never taken while the map is held.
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
