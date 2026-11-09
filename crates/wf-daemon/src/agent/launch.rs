//! Starting a supervised session.
//!
//! **An agent's id is its row's id**, which is why this is the one place that
//! mints a row before it knows what to launch: the hook URL carries that
//! number, so a report coming back needs no correlation and no guessing.
//!
//! The other rule here is an ordering, and it is the whole of
//! [`Daemon::start_agent_with`]'s awkward shape: everything the daemon must
//! know about an agent is in place **before** its session exists, because a
//! session starts its child and its reader thread together and the child can
//! be talking by the next line.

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
        let (account_env, account_unset) = self.account_env(project);
        // An agent's project starts everything as that agent.
        let agent = self.agent_of(project);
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
                // **The config of the account this project runs as**, which is
                // not necessarily the one this daemon was started under: a
                // checkout trusted in the wrong account's file is a checkout
                // the CLI still stops on.
                let trusted = match self.account_of(project) {
                    Some(account) if trust::allowed() => trust::accept_in(
                        &wf_agent::accounts::config_file_of(&account),
                        &cut.path,
                        std::slice::from_ref(&repo),
                        Some(&backups),
                    ),
                    _ => trust::accept(&cut.path, std::slice::from_ref(&repo), Some(&backups)),
                };
                match trusted {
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
        let mut model = None;
        let mut minted = None;

        let plan_uuid = uuid.clone();
        let agent_uuid = uuid;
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
                agent: agent.clone(),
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
            model = harness.model_of(&launch);
            // **Known as an agent before the child that reports to it
            // exists.** This runs inside `make`, which `start_session_with`
            // calls *before* it spawns the session — and a session spawns the
            // child and its reader thread together, so the first byte of
            // output can be scanned, typed and handed to [`Daemon::progress`]
            // before `start_session_with` has returned. Registered afterwards,
            // as this was, that first event finds no agent in the map and is
            // refused: a child whose opening bytes are its only progress
            // signal leaves its row saying `fresh` for the rest of its life.
            //
            // **And a child that *died* in the window defeated "tell the
            // machine first"** — the rule [`Daemon::exited`] is built on. That
            // call would find no machine to tell, and then the registration
            // below put a `Fresh` one on a row already marked terminated. The
            // reader and the waiter are separate threads, so output buffered
            // behind the exit can still raise `Progress(true)` after it; the
            // `State::Gone` that would have refused it was never recorded, so
            // it moves the machine to `Working` and **repaints a dead row as
            // running**. That is the worst of this, and the least visible.
            //
            // Microseconds wide, and it still cost a `ubuntu-latest` run,
            // where the child is `sh` rather than a shell that takes most of a
            // second to start. Registered here there is no window at all.
            //
            // After `launch`, because everything above can fail with `?` and
            // an agent registered for a launch that never happened would
            // outlive its own row.
            self.agents.lock().expect("agents lock").insert(
                id,
                Agent {
                    machine: Machine::new(),
                    settings: settings.clone(),
                    uuid: agent_uuid,
                    harness: *harness,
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

        let id = match started {
            Ok(id) => id,
            Err(e) => {
                // The row is already gone; what was set up for it goes too —
                // including the registration above, for the one failure that
                // can happen after it: the session itself refusing to spawn.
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
        // A new session in an archived project is somebody working on it
        // again, so it comes out of the archive by itself.
        self.set_archived(project, false);
        self.note_freedoms(id, freedoms);
        self.note_model(id, model);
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
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use wf_agent::harness::Harness;
    use wf_core::status;

    use crate::daemon::Daemon;

    use super::name_for;
    use super::NAME_CHARS;

    /// A harness that says it is busy the instant it starts and then does
    /// nothing at all — the whole of what the delivery path needs to carry.
    fn eager_shell() -> Harness {
        Harness {
            id: "test",
            label: "a shell that speaks at once",
            program: if cfg!(windows) { "powershell" } else { "sh" },
            session_id_flag: None,
            settings_flag: None,
            name_flag: None,
            model_flag: None,
            effort_flag: None,
            permission_mode_flag: None,
            resume_flag: None,
            agent_flag: None,
            positional_prompt: false,
            asks_about_new_directories: false,
            extra_args: if cfg!(windows) {
                &[
                    "-NoProfile",
                    "-Command",
                    "Write-Host -NoNewline ([char]27 + ']9;4;1;0' + [char]7); Start-Sleep -Seconds 30",
                ]
            } else {
                &["-c", "printf '\x1b]9;4;1;0\x07'; sleep 30"]
            },
        }
    }

    /// **The first thing a child says is not lost to the launch that started
    /// it.** (The `ubuntu-latest` failure of 2026-09-25.)
    ///
    /// A session's reader thread goes up with the session, so a child that
    /// speaks at once can be scanned and reported before the call that
    /// launched it has returned. Registered after that call, the agent is not
    /// in the map when the report arrives and it is dropped without a word —
    /// and a progress signal a child sends once is then never sent again.
    ///
    /// The window is pinned here rather than raced for: the sessions map is
    /// held, and `start_session_with` takes it **after** the session, the
    /// child and the reader are all up. So the launch stops at exactly the
    /// moment the old order had its gap, with the child already talking, and
    /// whether the row moves decides the test. Loose, it is microseconds wide
    /// and passes by luck forty times out of forty — which is how it reached
    /// `main`.
    #[test]
    fn an_agent_is_known_before_its_child_can_say_anything() {
        let patience = Duration::from_secs(30);
        let daemon = Daemon::new();
        daemon.with_state_dir(std::env::temp_dir().join(format!(
            "workflow-eager-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        )));
        let project = daemon
            .add_project(&std::env::temp_dir())
            .expect("a project");

        let held = daemon.sessions.lock().expect("sessions lock");
        let launching = Arc::clone(&daemon);
        let launcher = std::thread::spawn(move || {
            launching.start_agent_with(&eager_shell(), project, None, "speak at once".into())
        });

        // What the row says while the launch is pinned. Nothing else can move
        // it: no hook is registered, no client is attached, and the only word
        // out of this child is the one it sent before we got here.
        let until = Instant::now() + patience;
        let mut said = None;
        while Instant::now() < until && said.as_deref() != Some(status::RUNNING) {
            // **What the machine says, not merely whether it said the one
            // word.** A child that dies instead of speaking — a shell that
            // exits, an `extra_args` that is wrong on this platform — reaches
            // `Gone` and never says `running` either, and a message that
            // blamed the registration for that would be the same kind of
            // false diagnosis this test was written because of.
            said = daemon
                .agents
                .lock()
                .expect("agents lock")
                .values()
                .map(|agent| agent.machine.status().to_string())
                .next();
            if said.as_deref() != Some(status::RUNNING) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        drop(held);

        let started = launcher.join().expect("the launching thread");
        daemon.shutdown();
        started.expect("the agent launches");
        match said.as_deref() {
            Some(status::RUNNING) => {}
            None => panic!(
                "no agent was registered at all while the launch was pinned, so the \
                 child's progress signal had nowhere to go"
            ),
            Some(other) => panic!(
                "the agent was registered but its machine says {other:?} rather than \
                 {:?}: either the progress signal never reached it, or the child died \
                 instead of speaking",
                status::RUNNING
            ),
        }
    }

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
