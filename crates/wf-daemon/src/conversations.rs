//! The conversations a project already has, as rows.
//!
//! A project's list is every Claude conversation kept for its folder that has
//! not been archived — however it was started, in this app or in a terminal
//! last week. The disk is the source of truth (`wf_agent::conversations` reads
//! it); this is how what it says becomes rows a client can show.
//!
//! **A conversation that is not running is a row without a process.** It
//! carries the status `saved`, and picking it up is [`Daemon::start_again`]
//! with a different source for the conversation id: the row's own, rather than
//! one an agent was launched with. That is the whole of why this adds no new
//! way to start anything.
//!
//! **One that is running in another window is listed and not offered.** The
//! CLI's registry says which process has it open; two processes writing one
//! transcript interleave it, so [`Daemon::start_again`] refuses and the row
//! says `elsewhere`. Whether that process is still there is asked of the
//! operating system, because the registry keeps entries for ones that are not.
//!
//! **A conversation this daemon launched is not scanned in a second time.**
//! Its row already exists and its id is the one it was launched with, so a
//! transcript with that id is skipped; and when a saved row is picked up, the
//! saved row goes, because the new one owns the conversation now.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use wf_agent::conversations;
use wf_agent::harness::{Harness, CLAUDE_CODE};
use wf_core::proto::{Entity, EntityId, Project, Session as SessionRow};
use wf_core::status;

use crate::contain;
use crate::daemon::Daemon;

/// How long between looks at the disk. Slower than the checkouts' two seconds:
/// nobody is waiting on a conversation to appear the way they wait on a branch
/// they have just cut, and each look lists a directory per project.
pub const EVERY: Duration = Duration::from_secs(3);

/// What a conversation row needs to be picked up: which conversation it is, and
/// which program to ask. Everything else — where, under what name — is on the
/// row.
#[derive(Clone)]
pub struct Past {
    pub uuid: String,
    pub harness: Harness,
}

/// Seconds since the epoch, for a row's "last moved".
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Keep the conversation rows in step with the disk, for as long as the daemon
/// runs.
pub async fn watch(daemon: Arc<Daemon>) {
    loop {
        let this = Arc::clone(&daemon);
        let _ = tokio::task::spawn_blocking(move || this.scan_conversations()).await;
        tokio::time::sleep(EVERY).await;
    }
}

impl Daemon {
    /// Start looking at the disk for conversations. Called by the binary and by
    /// nothing else: a daemon in a test would otherwise list the home directory
    /// of whoever ran it.
    pub fn with_conversations(&self) {
        self.watching.store(true, Ordering::SeqCst);
    }

    /// The same, reading the CLI's state from `dir` rather than from wherever
    /// the environment says it is.
    pub fn with_conversations_in(&self, dir: std::path::PathBuf) {
        *self.config_root.lock().expect("config root lock") = Some(dir);
        self.with_conversations();
    }

    /// One pass over every project.
    pub fn scan_conversations(&self) {
        if !self.watching.load(Ordering::SeqCst) {
            return;
        }
        for project in self.projects() {
            self.scan_project(&project);
        }
    }

    /// One project, now — for a project that has just been added, so its list
    /// is there with the project and not three seconds after it.
    pub fn scan_conversations_of(&self, project: EntityId) {
        if !self.watching.load(Ordering::SeqCst) {
            return;
        }
        if let Some(row) = self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Project(p) if p.id == project => Some(p.clone()),
                _ => None,
            })
        }) {
            self.scan_project(&row);
        }
    }

    fn scan_project(&self, project: &Project) {
        let root = self.config_root.lock().expect("config root lock").clone();
        let found = {
            let mut cache = self.transcripts.lock().expect("transcripts lock");
            match root {
                Some(dir) => conversations::list_in(&dir, &project.path, &mut cache),
                None => conversations::list(&project.path, &mut cache),
            }
        };
        // Ours already: launched here, with this id. Taken as a copy so no lock
        // is held while the rows are changed (the order `agents` is held in is
        // written up on the field).
        let launched: HashSet<String> = self
            .agents
            .lock()
            .expect("agents lock")
            .values()
            .map(|agent| agent.uuid.clone())
            .collect();
        // Copied out before the world is looked at, so the two locks are never
        // held together.
        let saved: Vec<(EntityId, String)> = self
            .past
            .lock()
            .expect("past lock")
            .iter()
            .map(|(id, past)| (*id, past.uuid.clone()))
            .collect();
        let have: HashMap<String, EntityId> = saved
            .into_iter()
            .filter(|(id, _)| self.parent_of(*id) == Some(project.id))
            .map(|(id, uuid)| (uuid, id))
            .collect();

        let mut listed = HashSet::new();
        for f in &found {
            if launched.contains(&f.id) {
                continue;
            }
            listed.insert(f.id.clone());
            let state = if f.pid.is_some_and(contain::alive) {
                status::ELSEWHERE
            } else {
                status::PAST
            };
            match have.get(&f.id) {
                Some(&id) => self.touch_session(id, &f.title, state, f.updated),
                None => {
                    let id = self.insert(|id| {
                        Entity::Session(SessionRow {
                            id,
                            parent: project.id,
                            name: f.title.clone(),
                            status: state.to_string(),
                            permission_mode: None,
                            updated: f.updated,
                        })
                    });
                    self.past.lock().expect("past lock").insert(
                        id,
                        Past {
                            uuid: f.id.clone(),
                            harness: CLAUDE_CODE,
                        },
                    );
                }
            }
        }
        // Archived, or picked up by a session of this daemon's own: either way
        // the transcript is not a row of its own any more.
        for (uuid, id) in have {
            if !listed.contains(&uuid) {
                self.remove_entity(id);
            }
        }
    }

    /// The row a session sits under.
    fn parent_of(&self, session: EntityId) -> Option<EntityId> {
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Session(s) if s.id == session => Some(s.parent),
                _ => None,
            })
        })
    }

    /// Whether this row is a saved conversation rather than a running session.
    pub(crate) fn is_past(&self, session: EntityId) -> bool {
        self.past.lock().expect("past lock").contains_key(&session)
    }

    /// The conversation a saved row stands for.
    pub(crate) fn past_of(&self, session: EntityId) -> Option<Past> {
        self.past.lock().expect("past lock").get(&session).cloned()
    }

    /// Whether the row says something has this conversation open already.
    pub(crate) fn is_elsewhere(&self, session: EntityId) -> bool {
        self.with_world(|entities| {
            entities.iter().any(|e| {
                matches!(e, Entity::Session(s) if s.id == session && s.status == status::ELSEWHERE)
            })
        })
    }

    /// Whether a task started under `parent` may be given a checkout of its own:
    /// only if the project it belongs to was set up that way.
    pub fn allows_checkouts(&self, parent: EntityId) -> bool {
        self.with_world(|entities| {
            let project = entities.iter().find_map(|e| match e {
                Entity::Project(p) if p.id == parent => Some(p.id),
                Entity::Worktree(w) if w.id == parent => Some(w.project),
                _ => None,
            });
            entities
                .iter()
                .any(|e| matches!(e, Entity::Project(p) if Some(p.id) == project && p.isolated))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A config directory with one project's history in it, and the project.
    struct Setup {
        config: PathBuf,
        folder: PathBuf,
        daemon: Arc<Daemon>,
        project: EntityId,
    }

    impl Setup {
        fn new(name: &str) -> Setup {
            let base = std::env::temp_dir().join(format!("wf-past-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let folder = base.join("work");
            let config = base.join("config");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::create_dir_all(&config).unwrap();
            let daemon = Daemon::new();
            daemon.with_state_dir(base.join("state"));
            daemon.with_conversations_in(config.clone());
            // The folder as the daemon spells it, which is what the CLI's
            // directory name is made from.
            let folder = crate::projects::tidy(&folder).unwrap();
            let project = daemon.add_project(&folder).expect("a project");
            Setup {
                config,
                folder,
                daemon,
                project,
            }
        }

        fn transcripts(&self) -> PathBuf {
            let dir = self
                .config
                .join("projects")
                .join(conversations::slug(&self.folder.display().to_string()));
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn write(&self, id: &str, prompt: &str) {
            let line = format!(
                "{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{prompt}\"}}}}"
            );
            std::fs::write(self.transcripts().join(format!("{id}.jsonl")), line).unwrap();
        }

        fn rows(&self) -> Vec<SessionRow> {
            self.daemon.with_world(|entities| {
                entities
                    .iter()
                    .filter_map(|e| match e {
                        Entity::Session(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect()
            })
        }

        fn clean_up(&self) {
            self.daemon.shutdown();
            let base: &Path = self.config.parent().unwrap();
            let _ = std::fs::remove_dir_all(base);
        }
    }

    #[test]
    fn every_unarchived_conversation_is_a_saved_row_under_its_project() {
        let s = Setup::new("rows");
        s.write("aaa", "add dark mode");
        s.write("bbb", "fix the flaky test");
        s.daemon.scan_conversations();

        let mut rows: Vec<_> = s
            .rows()
            .into_iter()
            .map(|r| (r.name, r.status, r.parent))
            .collect();
        rows.sort();
        assert_eq!(
            rows,
            [
                ("add dark mode".into(), status::PAST.into(), s.project),
                ("fix the flaky test".into(), status::PAST.into(), s.project),
            ]
        );

        // Scanning again is not news: no duplicates.
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 2);
        s.clean_up();
    }

    #[test]
    fn archiving_one_takes_its_row_away_and_nothing_else_moves() {
        let s = Setup::new("archive");
        s.write("aaa", "keep me");
        s.write("bbb", "archive me");
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 2);

        std::fs::remove_file(s.transcripts().join("bbb.jsonl")).unwrap();
        s.daemon.scan_conversations();
        let rows = s.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "keep me");
        assert_eq!(
            s.daemon.past.lock().unwrap().len(),
            1,
            "and it is forgotten"
        );
        s.clean_up();
    }

    #[test]
    fn a_new_conversation_appears_on_the_next_look() {
        let s = Setup::new("appear");
        s.daemon.scan_conversations();
        assert!(s.rows().is_empty());
        s.write("ccc", "started in a terminal");
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 1);
        s.clean_up();
    }

    #[test]
    fn one_open_in_another_window_is_listed_and_refused() {
        let s = Setup::new("elsewhere");
        s.write("live", "somebody has this open");
        // This test's own process: certainly alive, and not a session of ours.
        std::fs::create_dir_all(s.config.join("sessions")).unwrap();
        std::fs::write(
            s.config.join("sessions").join("1.json"),
            format!("{{\"pid\":{},\"sessionId\":\"live\"}}", std::process::id()),
        )
        .unwrap();
        s.daemon.scan_conversations();

        let rows = s.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, status::ELSEWHERE);
        let refused = s.daemon.start_again(rows[0].id).expect_err("refused");
        assert!(refused.to_string().contains("another window"), "{refused}");
        assert_eq!(s.rows().len(), 1, "and the row is still there");
        s.clean_up();
    }

    /// A harness that stays up, so what becomes of the saved row can be seen.
    fn steady() -> wf_agent::harness::Harness {
        wf_agent::harness::Harness {
            id: "test",
            label: "a shell that waits",
            program: if cfg!(windows) { "powershell" } else { "sh" },
            session_id_flag: None,
            settings_flag: None,
            name_flag: None,
            model_flag: None,
            effort_flag: None,
            permission_mode_flag: None,
            resume_flag: None,
            positional_prompt: false,
            asks_about_new_directories: false,
            extra_args: if cfg!(windows) {
                &["-NoProfile", "-Command", "Start-Sleep -Seconds 30"]
            } else {
                &["-c", "sleep 30"]
            },
        }
    }

    #[test]
    fn picking_one_up_starts_a_session_and_the_saved_row_is_gone() {
        let s = Setup::new("pickup");
        s.write("aaa", "carry on with this");
        s.daemon.scan_conversations();
        let saved = s.rows().remove(0);
        // Whatever program is asked for, the row is what is under test.
        s.daemon
            .past
            .lock()
            .unwrap()
            .get_mut(&saved.id)
            .unwrap()
            .harness = steady();

        let started = s.daemon.start_again(saved.id).expect("picked up");
        let rows = s.rows();
        assert_eq!(rows.len(), 1, "one row, not the saved one and the new one");
        assert_eq!(rows[0].id, started);
        assert_ne!(rows[0].status, status::PAST);
        assert!(
            s.daemon.session(started).is_some(),
            "with a process behind it"
        );

        // The next look at the disk does not list that transcript again: the
        // session that has it owns it.
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 1);
        s.clean_up();
    }

    #[test]
    fn a_daemon_that_was_not_told_to_look_lists_nothing() {
        let daemon = Daemon::new();
        let project = daemon
            .add_project(&std::env::temp_dir())
            .expect("a project");
        daemon.scan_conversations();
        daemon.scan_conversations_of(project);
        assert!(
            daemon.with_world(|entities| entities.iter().all(|e| !matches!(e, Entity::Session(_))))
        );
    }

    #[test]
    fn a_project_is_not_isolated_until_it_is_set_up_that_way() {
        let daemon = Daemon::new();
        let project = daemon
            .add_project(&std::env::temp_dir())
            .expect("a project");
        assert!(!daemon.allows_checkouts(project));
        assert!(daemon.set_isolated(project, true));
        assert!(daemon.allows_checkouts(project));
        assert!(daemon.set_isolated(project, false));
        assert!(!daemon.allows_checkouts(project));
        assert!(!daemon.set_isolated(EntityId(9999), true));
    }
}
