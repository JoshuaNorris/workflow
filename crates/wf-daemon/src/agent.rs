//! Supervised sessions: starting one, hearing from it, talking to it, and
//! putting its worktree away.
//!
//! The daemon owns the sessions, so this is where Layer 4 is *used* rather than
//! where it lives — everything with an opinion about Claude Code is in
//! `wf-agent`, and the word "claude" appears in this crate exactly nowhere.
//!
//! The one shape worth knowing: **an agent's id is its row's id**. The hook URL
//! it is launched with carries that number, so a report coming back needs no
//! correlation, no session-id discovery, and no guessing which session a
//! payload belongs to. That is what minting the session id ourselves buys.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use wf_agent::harness::{Harness, Plan, ACCEPT_EDITS, CLAUDE_CODE};
use wf_agent::hooks::{HookEvent, Settings};
use wf_agent::status::Machine;
use wf_agent::{rand, trust, worktree};
use wf_core::proto::{Entity, EntityId, Worktree as WorktreeRow};

use crate::daemon::Daemon;
use crate::session::Spawn;

/// How long after a prompt the Enter goes in.
///
/// Separate from the paste on purpose (L4 D7): every agent TUI gets confused by
/// a paste that ends in a carriage return, because it reads it as submit
/// halfway through. The gap is what makes them two events.
pub const ENTER_DELAY: Duration = Duration::from_millis(150);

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

/// Where a copy of the CLI's config goes before we edit it (T3). Ours, under
/// this daemon's own state, rather than a file left beside theirs.
fn dir_for_backups(state: &std::path::Path) -> PathBuf {
    state.join("claude-config")
}

/// How long a name taken from a prompt may be.
const NAME_WORDS: usize = 6;
const NAME_CHARS: usize = 40;

/// What the daemon keeps about a supervised session.
pub struct Agent {
    /// What it is doing, as far as anyone can tell.
    pub machine: Machine,
    /// The settings file it was launched with, ours to delete.
    pub settings: Option<PathBuf>,
    /// The session id we minted for it — what a resume uses.
    pub uuid: String,
    /// The harness it was launched with, so picking it up again asks the same
    /// program rather than the built-in one.
    pub harness: Harness,
}

impl Daemon {
    /// Start an agent under `parent`, cutting a worktree for `branch` first if
    /// there is one.
    ///
    /// Blocking, deliberately: cutting a worktree fetches, and callers run this
    /// where blocking is allowed rather than pretending it is quick.
    pub fn start_agent(
        self: &Arc<Self>,
        parent: EntityId,
        branch: Option<String>,
        prompt: String,
    ) -> io::Result<EntityId> {
        self.start_agent_with(&CLAUDE_CODE, parent, branch, prompt)
    }

    /// The same, with the harness named rather than assumed.
    ///
    /// There is one harness and there will be one (Josh answered "Claude Code
    /// only"), so this exists for two narrower reasons: a test can supervise
    /// something harmless that is certainly installed, and a second harness, if
    /// one is ever earned, is a value here rather than an edit everywhere.
    pub fn start_agent_with(
        self: &Arc<Self>,
        harness: &Harness,
        parent: EntityId,
        branch: Option<String>,
        prompt: String,
    ) -> io::Result<EntityId> {
        let (project, mut cwd) = self.locate(parent)?;
        let mut parent = parent;
        // **Before anything is cut.** Finding out that the CLI is missing after
        // a branch and a checkout exist leaves the person to clean up after a
        // launch that never happened, and the answer is the same either way.
        if !harness.installed() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} is not installed, or not on this PATH", harness.label),
            ));
        }

        if let Some(branch) = branch.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            let (_, repo) = self.locate(project)?;
            // Cut it and give it a row without the reconcile getting between
            // the two and adopting a checkout that is already ours.
            let _settling = self.checkout_lock();
            let cut = worktree::create(&repo, branch)?;
            let path = cut.path.display().to_string();
            parent = self.insert_entity(|id| {
                Entity::Worktree(WorktreeRow {
                    id,
                    project,
                    name: cut.branch.clone(),
                    path: path.clone(),
                    // We cut it, so we may put it away. Recorded here and never
                    // worked out from the path afterwards.
                    ours: true,
                })
            });
            // **Only for a checkout we cut, and only before anything is in
            // it** (T3). A CLI that stops on a directory it has not seen is
            // stopped on every worktree this app makes, because each one is a
            // new directory — and nothing in the app can answer the question,
            // so the row says "started" over an agent that has done nothing.
            // A directory a person pointed us at is never touched.
            if harness.asks_about_new_directories {
                let backups = dir_for_backups(&self.state_dir());
                match trust::accept(&cut.path, std::slice::from_ref(&repo), Some(&backups)) {
                    Ok(what) => crate::log(format_args!("{}", what.said())),
                    // Not a reason to refuse a launch. The worst case is the
                    // dialog we have today, in a pane, where a person can
                    // answer it.
                    Err(e) => crate::log(format_args!(
                        "could not say that {} is trusted ({e}); the CLI will ask",
                        cut.path.display()
                    )),
                }
            }
            cwd = cut.path;
        }

        let name = name_for(&prompt, branch.as_deref());
        let uuid = rand::uuid();
        let hooks = self.hooks.get().cloned();
        let dir = self.state_dir();
        let mut settings = None;
        let mut registered = None;

        let plan_uuid = uuid.clone();
        let started = self.start_session_with(parent, &name, |id| {
            // The URL carries this row's id, which is why the row had to exist
            // before the argv could.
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
                session_id: plan_uuid,
                settings: file,
                name: name.clone(),
                prompt: prompt.clone(),
                // **Not bypass** (Josh, 2026-09-24, reversing his answer of
                // 2026-09-23). Free to edit files in the checkout it was given
                // for that purpose; asked about everything else. The status
                // machine handles either, so this is a value, not a fork.
                //
                // It also takes one of T3's two dialogs off the launch path:
                // the bypass disclaimer is shown once per account and blocks
                // everything behind it, and nothing in the app could answer
                // it. What is left there is the per-directory trust question,
                // which this does not touch.
                permission_mode: Some(ACCEPT_EDITS.to_string()),
                ..Plan::default()
            };
            let launch = harness.launch(&plan)?;
            Ok(Spawn {
                program: launch.program,
                args: launch.args,
                cwd: cwd.clone(),
                env: Vec::new(),
            })
        });

        let id = match started {
            Ok(id) => id,
            Err(e) => {
                // The row is already gone; what was set up for it goes too.
                if let (Some(server), Some(agent)) = (&hooks, registered) {
                    server.forget(agent);
                }
                if let Some(file) = settings {
                    let _ = std::fs::remove_file(file);
                }
                return Err(e);
            }
        };
        self.agents.lock().expect("agents lock").insert(
            id,
            Agent {
                machine: Machine::new(),
                settings,
                uuid,
                harness: *harness,
            },
        );
        Ok(id)
    }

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

    /// Say something to a live session without attaching to it.
    ///
    /// Needs a runtime: the Enter goes in after the paste, on a timer.
    ///
    /// Called straight from the connection loop, which is only safe because
    /// the paste is handed to the session's writer rather than written here
    /// (T4). It was the other door into the same bug as `Input`: a prompt is
    /// the one thing a person sends that is routinely megabytes long, and it
    /// stalled every other client for as long as the child took to read it.
    /// The Enter still lands after the text — both go down the same queue, in
    /// the order they were handed over.
    pub fn prompt(&self, id: EntityId, text: &str) {
        let Some(session) = self.session(id) else {
            return;
        };
        let text = sanitize(text);
        if text.is_empty() {
            return;
        }
        session.paste(&text);
        tokio::spawn(async move {
            tokio::time::sleep(ENTER_DELAY).await;
            session.write(b"\r");
        });
    }

    /// Put a worktree away: end what is running in it, then remove it.
    ///
    /// Refused for a checkout we did not cut. That asymmetry is the whole
    /// reason ownership is recorded on the row: a project's own working
    /// directory is where the user works, and nothing here may touch it.
    pub fn reclaim(self: &Arc<Self>, id: EntityId) -> io::Result<()> {
        let (project, path, ours) = self
            .with_world(|entities| {
                entities.iter().find_map(|e| match e {
                    Entity::Worktree(w) if w.id == id => {
                        Some((w.project, PathBuf::from(&w.path), w.ours))
                    }
                    _ => None,
                })
            })
            .ok_or_else(|| io::Error::other("no such worktree"))?;
        if !ours {
            return Err(io::Error::other(
                "that checkout was not made here, so it is not ours to remove",
            ));
        }

        // First, because on Windows a live process's working directory cannot
        // be removed at all — not by git, and not by anything else.
        let running: Vec<EntityId> = self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Session(s) if s.parent == id => Some(s.id),
                    _ => None,
                })
                .collect()
        });
        self.end_sessions(&running);

        let (_, repo) = self.locate(project)?;
        let _settling = self.checkout_lock();
        worktree::remove(&repo, &path)?;
        self.remove_entity(id);
        Ok(())
    }

    /// Close an agent's hook channel: the token it reported with, and the file
    /// that told it where. What we know about it stays, so the conversation can
    /// still be picked up again.
    pub(crate) fn retire_agent(&self, id: EntityId) {
        if let Some(server) = self.hooks.get() {
            server.forget(id.0);
        }
        let settings = self
            .agents
            .lock()
            .expect("agents lock")
            .get_mut(&id)
            .and_then(|agent| agent.settings.take());
        if let Some(path) = settings {
            let _ = std::fs::remove_file(path);
        }
    }

    /// The same, and forget the session entirely. For a row that is going away.
    pub(crate) fn forget_agent(&self, id: EntityId) {
        self.retire_agent(id);
        self.agents.lock().expect("agents lock").remove(&id);
    }

    /// The project an entity belongs to, and the directory it stands for.
    pub(crate) fn locate(&self, id: EntityId) -> io::Result<(EntityId, PathBuf)> {
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Project(p) if p.id == id => Some((p.id, PathBuf::from(&p.path))),
                Entity::Worktree(w) if w.id == id => Some((w.project, PathBuf::from(&w.path))),
                _ => None,
            })
        })
        .ok_or_else(|| io::Error::other("nothing to start an agent in"))
    }
}

/// What to call a session.
///
/// The first few words of what it was asked to do, which is what a person
/// actually recognises a row by. Nebula spends an injected system prompt and a
/// round trip per turn on this; six words are free and are right about as
/// often. **Only ever the first prompt**: a subagent finishing comes back as a
/// prompt too, and a row called `<task-notification>` helps nobody.
pub fn name_for(prompt: &str, branch: Option<&str>) -> String {
    let words: Vec<&str> = prompt.split_whitespace().take(NAME_WORDS).collect();
    let from_prompt = words.join(" ");
    let name = if from_prompt.trim().is_empty() {
        branch.unwrap_or("agent").trim().to_string()
    } else {
        from_prompt
    };
    let short: String = name.chars().take(NAME_CHARS).collect();
    if short.is_empty() {
        "agent".to_string()
    } else {
        short
    }
}

/// A prompt, made safe to paste into a terminal.
///
/// Escapes and control bytes are stripped: pasted text must arrive as text, and
/// an escape sequence in it would reach the CLI as keystrokes — which is a way
/// to make an agent do something nobody typed. Newlines and tabs stay, because
/// a multi-line prompt is an ordinary thing to send.
pub fn sanitize(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_named_after_what_it_was_asked_to_do() {
        assert_eq!(
            name_for("fix the flaky test in the tree module please", None),
            "fix the flaky test in the"
        );
    }

    #[test]
    fn a_nameless_prompt_falls_back_to_the_branch() {
        assert_eq!(name_for("   ", Some("feat/x")), "feat/x");
        assert_eq!(name_for("", None), "agent");
    }

    #[test]
    fn a_name_is_never_a_paragraph() {
        let name = name_for(&"word ".repeat(50), None);
        assert!(name.chars().count() <= NAME_CHARS, "{name}");
    }

    #[test]
    fn an_escape_in_a_prompt_never_reaches_the_child() {
        let sneaky = "do the thing\u{1b}[200~\u{1b}]0;title\u{7}";
        let clean = sanitize(sneaky);
        assert!(!clean.contains('\u{1b}'), "{clean:?}");
        assert!(!clean.contains('\u{7}'), "{clean:?}");
        assert!(clean.starts_with("do the thing"));
    }

    #[test]
    fn a_multi_line_prompt_stays_multi_line() {
        assert_eq!(
            sanitize("first\r\nsecond\n\tthird"),
            "first\nsecond\n\tthird"
        );
    }

    #[test]
    fn nothing_worth_sending_is_nothing() {
        assert!(sanitize("  \r\n ").is_empty());
        assert!(sanitize("\u{1b}\u{1b}").is_empty());
    }
}
