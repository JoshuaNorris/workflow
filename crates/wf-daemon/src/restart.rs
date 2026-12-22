//! Starting a session again, after it has ended.
//!
//! One verb over two kinds of session, because a person pressing "start this
//! again" is not thinking about which kind it is. An agent picks its
//! conversation up where it left off; anything else runs the same program in
//! the same place a second time. The daemon decides which, from what it knows
//! about the row — the client asks for neither.
//!
//! **A new row, never the old one restarted.** Rebinding a live pane to a
//! second process is the plan's `session_installs`, and a row whose screen
//! quietly becomes a different process's is worse than an honest second row:
//! the old one keeps its last screen, which is usually the reason anyone is
//! looking at it. The new row arrives as an `Upserted` and the client that
//! asked is told which it is, so its pane follows without anyone rebinding
//! anything.
//!
//! **One at a time.** The check and the spawn are held under one gate
//! ([`Daemon::spawn_gate`]): two clients pressing at once, or one person
//! pressing twice, must produce one session and not two agents talking over
//! each other in the same conversation. What makes the second ask fail rather
//! than duplicate is that starting again *consumes* what it needs — the
//! agent's conversation, or the recipe — so the old row has nothing left to
//! start from. Consumed on success only: an attempt that failed leaves the row
//! exactly as it was, able to be tried again when whatever went wrong is
//! fixed.

use std::io;
use std::sync::Arc;

use wf_agent::harness::Plan;
use wf_agent::hooks::Settings;
use wf_agent::status::Machine;
use wf_core::proto::{Entity, EntityId};

use crate::agent::Agent;
use crate::daemon::Daemon;
use crate::session::Spawn;

impl Daemon {
    /// Start `session` again, as a session of its own.
    ///
    /// Refused while it is still running: two of the same agent in one
    /// conversation is the failure this exists to prevent, and a second copy
    /// of anything else is a surprise.
    pub fn start_again(self: &Arc<Self>, session: EntityId) -> io::Result<EntityId> {
        // Held across the check and the spawn both: the window between them is
        // exactly where two presses become two sessions.
        let _gate = self.spawn_gate();
        if self.session(session).is_some_and(|s| s.exit().is_none()) {
            return Err(io::Error::other("that session is still running"));
        }
        // Another window has it open: a second copy would write into the same
        // transcript, and neither would know.
        if self.is_elsewhere(session) {
            return Err(io::Error::other(
                "that conversation is open in another window; close it there first",
            ));
        }
        let was_saved = self.is_past(session);
        let started = if self.knows_agent(session) || was_saved {
            self.resume(session)
        } else {
            self.run_again(session)
        };
        // **Spent only once something has taken its place.** Both halves
        // matter. Without it, a row could be started again for ever; and it
        // has to happen on the agent path too, or an agent's old argv would
        // still be lying here and the next ask would start a *fresh*
        // conversation under a row that looks resumed. But a launch that
        // *failed* spends nothing: the program may be back tomorrow, and a row
        // that can never be started again because of one bad afternoon is a
        // worse answer than an error the person can read.
        if started.is_ok() {
            self.spend_recipe(session);
            // A saved conversation's row stood for the conversation and nothing
            // else. The session that has picked it up is the row now, so this
            // one goes rather than sit beside it saying the same thing.
            if was_saved {
                self.remove_entity(session);
            }
        }
        started
    }

    /// Anything that is not an agent: the same program, in the same place.
    fn run_again(self: &Arc<Self>, session: EntityId) -> io::Result<EntityId> {
        let what = self
            .recipe(session)
            .ok_or_else(|| io::Error::other("nothing is known about that session"))?;
        let (parent, name) = self.row(session)?;
        self.start_session(parent, &name, &what)
    }

    /// Where a session sits and what it is called.
    fn row(&self, session: EntityId) -> io::Result<(EntityId, String)> {
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Session(s) if s.id == session => Some((s.parent, s.name.clone())),
                _ => None,
            })
        })
        .ok_or_else(|| io::Error::other("no such session"))
    }

    /// An agent: the conversation carries on where it left off.
    ///
    /// If the transcript has been cleaned up in the meantime, the CLI says "no
    /// conversation found" and exits — the row goes grey and the pane says why,
    /// which is a better answer than anything this could invent.
    fn resume(self: &Arc<Self>, session: EntityId) -> io::Result<EntityId> {
        // A conversation this daemon launched, or one it found on disk.
        let known = self
            .agents
            .lock()
            .expect("agents lock")
            .get(&session)
            .map(|agent| (agent.uuid.clone(), agent.harness));
        let (uuid, harness) = known
            .or_else(|| self.past_of(session).map(|p| (p.uuid, p.harness)))
            .ok_or_else(|| io::Error::other("nothing is known about that session"))?;
        let (parent, name) = self.row(session)?;
        let (project, cwd) = self.locate(parent)?;
        let (account_env, account_unset) = self.account_env(project);
        // Said again on the way back in: the CLI brings back the conversation
        // but not the agent it was having it as.
        let agent = self.agent_of(project);
        let hooks = self.hooks.get().cloned();
        let dir = self.state_dir();
        let mut settings = None;
        let mut registered = None;
        let mut freedoms = None;
        let mut model = None;
        let mut minted = None;
        let started = self.start_session_with(parent, &name, |id| {
            let file = match &hooks {
                Some(server) => {
                    let token = server.register(id.0);
                    registered = Some(id.0);
                    Some(Settings::write(&dir, id.0, &server.url(id.0), &token)?)
                }
                None => None,
            };
            settings = file.clone();
            let plan = Plan {
                session_id: uuid.clone(),
                settings: file,
                name: name.clone(),
                resume: true,
                agent: agent.clone(),
                // **The same freedoms as a launch from nothing**, because
                // they come with the plan rather than from here. They did not
                // until 2026-09-25: this path asked for `bypassPermissions`,
                // which the CLI answers with a full-screen disclaimer that
                // nothing in this app can accept, so picking a task up again
                // stopped dead on a modal nobody could see.
                ..Plan::default()
            };
            let launch = harness.launch(&plan)?;
            freedoms = harness.permission_mode_of(&launch);
            model = harness.model_of(&launch);
            // **Before the session, and so before the child** — the same rule
            // as a first launch, for the same reason: the reader thread goes
            // up with the session, and whatever the child says in its first
            // instants reaches a daemon that does not yet know this row is an
            // agent at all. [`Daemon::start_agent_with`] says what gets lost.
            self.agents.lock().expect("agents lock").insert(
                id,
                Agent {
                    machine: Machine::new(),
                    settings: settings.clone(),
                    uuid: uuid.clone(),
                    harness,
                },
            );
            minted = Some(id);
            Ok(Spawn {
                program: launch.program,
                args: launch.args,
                cwd: cwd.clone(),
                env: account_env,
                env_remove: account_unset,
            })
        });
        // The same unwind the first launch does: a token nobody can report on
        // and a file with that token in it should not outlive a launch that
        // never happened — and nor should the registration above.
        let started = match started {
            Ok(started) => started,
            Err(e) => {
                if let Some(id) = minted {
                    self.agents.lock().expect("agents lock").remove(&id);
                }
                if let (Some(server), Some(agent)) = (&hooks, registered) {
                    server.forget(agent);
                }
                if let Some(file) = settings {
                    let _ = std::fs::remove_file(file);
                }
                return Err(e);
            }
        };
        // Picking a conversation up again is somebody working on the project
        // again — the same rule as a new session in it.
        self.set_archived(project, false);
        self.note_freedoms(started, freedoms);
        self.note_model(started, model);
        self.note_muted(started);
        // The old row keeps its screen but stops being the one that owns the
        // conversation, so nothing can resume it twice. The uuid it owned is
        // already on the new row: it was read at the top of this function,
        // which is where a resume finds out what to resume.
        self.agents.lock().expect("agents lock").remove(&session);
        Ok(started)
    }
}
