//! Starting a supervised session.
//!
//! **An agent's id is its row's id**, which is why this is the one place that
//! mints a row before it knows what to launch: the hook URL carries that
//! number, so a report coming back needs no correlation and no guessing.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use wf_agent::harness::{Harness, Plan, CLAUDE_CODE};
use wf_agent::hooks::Settings;
use wf_agent::status::Machine;
use wf_agent::{rand, trust, worktree};
use wf_core::proto::{Entity, EntityId, Worktree as WorktreeRow};

use crate::daemon::Daemon;
use crate::session::Spawn;

use super::Agent;

/// Where a copy of the CLI's config goes before we edit it (T3). Ours, under
/// this daemon's own state, rather than a file left beside theirs.
fn dir_for_backups(state: &std::path::Path) -> PathBuf {
    state.join("claude-config")
}

/// How long a name taken from a prompt may be.
const NAME_WORDS: usize = 6;
const NAME_CHARS: usize = 40;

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
        let mut freedoms = None;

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
                // The freedoms are not spelled here. They come with
                // `Plan::default()` — **not bypass** (Josh, 2026-09-24,
                // reversing his answer of 2026-09-23): free to edit files in
                // the checkout it was given for that purpose, asked about
                // everything else. Said in one place because saying it in two
                // is how resume came to launch with `bypassPermissions` and
                // stop dead on a disclaimer nothing here can answer.
                ..Plan::default()
            };
            let launch = harness.launch(&plan)?;
            freedoms = harness.permission_mode_of(&launch);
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
        self.note_freedoms(id, freedoms);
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

#[cfg(test)]
mod tests {
    use super::{name_for, NAME_CHARS};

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
}
