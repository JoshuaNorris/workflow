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

use wf_agent::accounts::{self, Account, Env, Registry};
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

    /// Read the accounts file from `path` rather than from the home directory,
    /// and start looking at the disk.
    pub fn with_accounts_file(&self, path: std::path::PathBuf) {
        *self.accounts_file.lock().expect("accounts file lock") = Some(path);
        self.with_conversations();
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
        let registry = self.registry();
        for project in self.projects() {
            self.scan_project(&project, registry.as_ref());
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
            self.scan_project(&row, self.registry().as_ref());
        }
    }

    /// The accounts file as it is now, or `None` where this daemon is not
    /// looking at the disk or the file is not there. Read each time: it is a
    /// few hundred bytes, and a change to it is meant to take effect without a
    /// restart.
    pub(crate) fn registry(&self) -> Option<Registry> {
        if !self.watching.load(Ordering::SeqCst) {
            return None;
        }
        let named = self
            .accounts_file
            .lock()
            .expect("accounts file lock")
            .clone();
        match named {
            Some(path) => Registry::load_from(&path),
            None => Registry::load(),
        }
    }

    /// Give a project the account the file says, unless somebody chose one.
    pub(crate) fn follow_accounts_file(&self, project: EntityId) {
        let Some(registry) = self.registry() else {
            return;
        };
        let Some(row) = self.project_row_of(project) else {
            return;
        };
        if !row.pinned {
            self.set_account(project, &registry.resolve(&row.path), false);
        }
    }

    pub(crate) fn project_row_of(&self, project: EntityId) -> Option<Project> {
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Project(p) if p.id == project => Some(p.clone()),
                _ => None,
            })
        })
    }

    /// The account a project's conversations belong to, if the file knows it.
    pub(crate) fn account_of(&self, project: EntityId) -> Option<Account> {
        let row = self.project_row_of(project)?;
        self.registry()?.account(&row.account).cloned()
    }

    /// What a session launched for this project must be told about its
    /// account: what to set and what to take away. Nothing for a project whose
    /// account is not known, which is how it behaved before accounts existed.
    pub(crate) fn account_env(&self, project: EntityId) -> (Vec<(String, String)>, Vec<String>) {
        const NAME: &str = "CLAUDE_CONFIG_DIR";
        match self.account_of(project).map(|a| accounts::env_for(&a)) {
            Some(Env::Set(dir)) => (
                vec![(NAME.to_string(), dir.display().to_string())],
                Vec::new(),
            ),
            Some(Env::Unset) => (Vec::new(), vec![NAME.to_string()]),
            None => (Vec::new(), Vec::new()),
        }
    }

    /// Choose a project's account, or hand the choice back to the file.
    ///
    /// An account the file does not have is refused in words that name the ones
    /// it does — a typo here would otherwise leave a project listing nothing
    /// and saying nothing.
    pub fn choose_account(&self, project: EntityId, account: Option<&str>) -> Result<(), String> {
        let registry = self.registry();
        let Some(row) = self.project_row_of(project) else {
            return Err("that project is no longer in the list".to_string());
        };
        match account.map(str::trim).filter(|a| !a.is_empty()) {
            Some(id) => {
                let known: Vec<String> = registry
                    .iter()
                    .flat_map(|r| r.accounts().iter().map(|a| a.id.clone()))
                    .collect();
                if !known.iter().any(|k| k == id) {
                    return Err(format!(
                        "there is no account called {id}; the accounts file has: {}",
                        if known.is_empty() {
                            "none".to_string()
                        } else {
                            known.join(", ")
                        }
                    ));
                }
                self.set_account(project, id, true);
            }
            None => {
                let followed = registry.map(|r| r.resolve(&row.path)).unwrap_or_default();
                self.set_account(project, &followed, false);
            }
        }
        self.scan_conversations_of(project);
        Ok(())
    }

    fn scan_project(&self, project: &Project, registry: Option<&Registry>) {
        // Follow the file first, so an edit to it moves a project's list within
        // a few seconds and not at the next restart.
        let mut project = project.clone();
        if let (false, Some(registry)) = (project.pinned, registry) {
            let account = registry.resolve(&project.path);
            if account != project.account {
                self.set_account(project.id, &account, false);
                project.account = account;
            }
        }
        let project = &project;
        let found = {
            let mut cache = self.transcripts.lock().expect("transcripts lock");
            match self.config_dir_of(project, registry) {
                Some(dir) => conversations::list_in(&dir, &project.path, &mut cache),
                None => conversations::list(&project.path, &mut cache),
            }
        };
        // **One folder, several projects.** An agent's project lists the
        // conversations had as that agent, and the folder's ordinary project
        // the ones had with no agent at all — whether this app started them or
        // a terminal did, because the transcript says which. Filtered before
        // anything below sees the list, so a conversation another project
        // lists is, to this one, not on disk at all.
        let found: Vec<conversations::Found> = found
            .into_iter()
            .filter(|f| f.agent.as_deref().unwrap_or_default() == project.agent)
            .collect();
        let archiving = self.archiving.lock().expect("archiving lock").clone();
        // Ours already: launched here, with this id. Taken as a copy so no lock
        // is held while the rows are changed (the order `agents` is held in is
        // written up on the field).
        let owned: Vec<(EntityId, String)> = self
            .agents
            .lock()
            .expect("agents lock")
            .iter()
            .map(|(id, agent)| (*id, agent.uuid.clone()))
            .collect();
        let launched: HashSet<String> = owned.iter().map(|(_, uuid)| uuid.clone()).collect();
        self.drop_archived(project.id, &owned, &found);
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
            if launched.contains(&f.id) || archiving.contains(&f.id) {
                if let Some((id, _)) = owned.iter().find(|(_, uuid)| uuid == &f.id) {
                    // A session of ours keeps the name it was started with
                    // until a person renames it; the CLI's own guesses do not
                    // rename it.
                    if f.named {
                        self.rename_session(*id, &f.title);
                    }
                    self.note_model(*id, f.model.clone());
                }
                continue;
            }
            // **The same conversation under a second id.** Resuming a
            // conversation with an unfinished reply makes the CLI park the work
            // in a background job with an id of its own, and that job is
            // registered as a process of its own — which listed, is the one
            // conversation twice. It is the continuation of its parent, so it is
            // not shown while the parent is (as a row of ours, or on disk).
            if f.parked_from
                .as_ref()
                .is_some_and(|p| launched.contains(p) || found.iter().any(|g| &g.id == p))
            {
                continue;
            }
            // Its own process, or a background job its work was parked in.
            let open = f.pid.into_iter().chain(f.jobs.iter().copied());
            let state = if open
                .into_iter()
                .any(|p| contain::is_process(p.pid, p.start))
            {
                status::ELSEWHERE
            } else {
                status::PAST
            };
            // **Put away, and written again by the process that still has it
            // open.** Archiving a conversation that is live in a terminal moves
            // its transcript while the CLI is still there, and the CLI writes
            // it back at the old path — a row that says "open elsewhere" and
            // cannot be touched. It stays hidden for as long as that process
            // lives; once it is gone the stub is listed like any other (and
            // the archive tool folds it back into the archived copy).
            {
                let mut put_away = self.put_away.lock().expect("put-away lock");
                if put_away.contains(&f.id) {
                    if state == status::ELSEWHERE {
                        continue;
                    }
                    put_away.remove(&f.id);
                }
            }
            listed.insert(f.id.clone());
            match have.get(&f.id) {
                Some(&id) => {
                    self.touch_session(id, &f.title, state, f.updated);
                    self.note_model(id, f.model.clone());
                }
                None => {
                    let waiting = self.waiting.lock().expect("waiting lock").contains(&f.id);
                    let id = self.insert(|id| {
                        Entity::Session(SessionRow {
                            id,
                            parent: project.id,
                            name: f.title.clone(),
                            status: state.to_string(),
                            permission_mode: None,
                            model: f.model.clone(),
                            waiting,
                            muted: self.is_muted(&f.id),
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
                if !launched.contains(&uuid) && !found.iter().any(|f| f.id == uuid) {
                    self.forget_waiting(&uuid);
                    self.forget_muted(&uuid);
                    self.put_away.lock().expect("put-away lock").insert(uuid);
                }
            }
        }
    }

    /// Where this project's conversations are kept: the one a test named, else
    /// its account's, else `None` for the CLI's own default.
    pub(crate) fn config_dir_of(
        &self,
        project: &Project,
        registry: Option<&Registry>,
    ) -> Option<std::path::PathBuf> {
        let root = self.config_root.lock().expect("config root lock").clone();
        root.or_else(|| {
            registry
                .and_then(|r| r.account(&project.account))
                .map(|a| a.config_dir.clone())
        })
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

    /// **One folder, a project per agent.** A conversation had as Hanz is
    /// listed under Hanz's project and nowhere else, one with no agent under
    /// the folder's ordinary project — wherever either was started, because
    /// the transcript is what says.
    #[test]
    fn an_agents_conversations_are_listed_under_its_project_alone() {
        let s = Setup::new("agents");
        let agents = s.folder.join(".claude").join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("hanz.md"),
            "---
name: hanz
---
You are Hanz.",
        )
        .unwrap();
        let hanz = s
            .daemon
            .add_project_as(&s.folder, "hanz")
            .expect("Hanz's project");
        assert_ne!(hanz, s.project, "a second project on the same folder");
        assert_eq!(s.daemon.project_row_of(hanz).unwrap().name, "Hanz");

        s.write("plain", "fix the flaky test");
        let with_hanz = [
            r#"{"type":"agent-setting","agentSetting":"hanz","sessionId":"x"}"#,
            r#"{"type":"user","message":{"role":"user","content":"plan my meals"}}"#,
        ]
        .join(
            "
",
        );
        std::fs::write(s.transcripts().join("withhanz.jsonl"), with_hanz).unwrap();
        s.daemon.scan_conversations();

        let mut rows: Vec<_> = s.rows().into_iter().map(|r| (r.name, r.parent)).collect();
        rows.sort();
        assert_eq!(
            rows,
            [
                ("fix the flaky test".into(), s.project),
                ("plan my meals".into(), hanz),
            ]
        );
        s.clean_up();
    }

    #[test]
    fn an_agent_the_folder_does_not_define_is_refused_by_name() {
        let s = Setup::new("no-agent");
        let none = s
            .daemon
            .add_project_as(&s.folder, "hanz")
            .expect_err("no agents");
        assert!(none.to_string().contains("defines no agents"), "{none}");

        let agents = s.folder.join(".claude").join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("hanz.md"),
            "---
name: hanz
---
",
        )
        .unwrap();
        let wrong = s
            .daemon
            .add_project_as(&s.folder, "hans")
            .expect_err("a typo");
        assert!(wrong.to_string().contains("it has hanz"), "{wrong}");
        assert_eq!(s.daemon.projects().len(), 1, "nothing was added");
        s.clean_up();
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
    fn archiving_a_saved_row_removes_it_at_once_and_moves_its_transcript() {
        let s = Setup::new("archive-action");
        s.write("aaa", "keep me");
        s.write("bbb", "archive me");
        s.daemon.scan_conversations();
        let row = s
            .rows()
            .into_iter()
            .find(|r| r.name == "archive me")
            .unwrap();

        s.daemon.archive(row.id).unwrap();
        assert!(!has_row(&s, row.id));
        assert!(!s.transcripts().join("bbb.jsonl").exists());
        assert!(s
            .config
            .join("session-archive")
            .join(conversations::slug(&s.folder.display().to_string()))
            .join("bbb.jsonl")
            .is_file());
        s.daemon.scan_conversations();
        let rows = s.rows();
        assert_eq!(rows.len(), 1, "and it does not come back: {rows:?}");
        assert_eq!(rows[0].name, "keep me");
        s.clean_up();
    }

    #[test]
    fn archiving_a_running_session_ends_it_and_moves_its_conversation() {
        let s = Setup::new("archive-running");
        let (id, uuid) = started(&s, &steady());
        s.write(&uuid, "do the thing");
        s.daemon.scan_conversations();

        s.daemon.archive(id).unwrap();
        assert!(!has_row(&s, id));
        assert!(!s.daemon.agents.lock().unwrap().contains_key(&id));
        assert!(!s.transcripts().join(format!("{uuid}.jsonl")).exists());
        s.daemon.scan_conversations();
        assert!(s.rows().is_empty(), "{:?}", s.rows());
        s.clean_up();
    }

    #[test]
    fn archiving_one_open_elsewhere_is_refused_and_its_row_stays() {
        let s = Setup::new("archive-elsewhere");
        s.write("live", "somebody has this open");
        std::fs::create_dir_all(s.config.join("sessions")).unwrap();
        std::fs::write(
            s.config.join("sessions").join("1.json"),
            format!(
                "{{\"pid\":{},\"sessionId\":\"live\",\"cwd\":\"x\"}}",
                std::process::id()
            ),
        )
        .unwrap();
        s.daemon.scan_conversations();
        let row = s.rows().remove(0);
        assert!(s.daemon.archive(row.id).is_err());
        assert!(has_row(&s, row.id));
        assert!(s.transcripts().join("live.jsonl").is_file());

        // Asked, and the person said archive it anyway.
        s.daemon.archive_anyway(row.id).unwrap();
        assert!(!has_row(&s, row.id));
        assert!(!s.transcripts().join("live.jsonl").is_file());
        s.clean_up();
    }

    #[test]
    fn archiving_a_project_puts_away_every_conversation_but_one_open_elsewhere() {
        let s = Setup::new("archive-project");
        s.write("aaa", "saved one");
        s.write("live", "somebody has this open");
        std::fs::create_dir_all(s.config.join("sessions")).unwrap();
        std::fs::write(
            s.config.join("sessions").join("1.json"),
            format!(
                "{{\"pid\":{},\"sessionId\":\"live\",\"cwd\":\"x\"}}",
                std::process::id()
            ),
        )
        .unwrap();
        let (running, uuid) = started(&s, &steady());
        s.write(&uuid, "running one");
        s.daemon.scan_conversations();

        s.daemon.archive_project(s.project, true).unwrap();
        let archived = |s: &Setup| s.daemon.project_row_of(s.project).unwrap().archived;
        assert!(archived(&s));
        let names: Vec<_> = s.rows().into_iter().map(|r| r.name).collect();
        assert_eq!(names, ["somebody has this open"], "only the one not ours");
        assert!(!s.daemon.agents.lock().unwrap().contains_key(&running));
        assert!(!s.transcripts().join("aaa.jsonl").exists());
        assert!(!s.transcripts().join(format!("{uuid}.jsonl")).exists());
        assert!(s.transcripts().join("live.jsonl").is_file());

        // Brought back, the project moves and its conversations stay away.
        s.daemon.archive_project(s.project, false).unwrap();
        assert!(!archived(&s));
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 1, "{:?}", s.rows());
        assert_eq!(s.daemon.archived(s.project).len(), 2);
        s.clean_up();
    }

    #[test]
    fn starting_a_session_in_an_archived_project_takes_it_out_of_the_archive() {
        let s = Setup::new("archive-start");
        s.daemon.archive_project(s.project, true).unwrap();
        assert!(s.daemon.project_row_of(s.project).unwrap().archived);
        started(&s, &steady());
        assert!(!s.daemon.project_row_of(s.project).unwrap().archived);
        s.clean_up();
    }

    #[test]
    fn archiving_a_project_nobody_has_is_refused() {
        let s = Setup::new("archive-nobody");
        assert!(s.daemon.archive_project(EntityId(999), true).is_err());
        s.clean_up();
    }

    #[test]
    fn a_put_away_conversation_is_offered_back_and_returns_as_a_row_at_once() {
        let s = Setup::new("unarchive-action");
        s.write("aaa", "keep me");
        s.write("bbb", "archive me");
        s.daemon.scan_conversations();
        let row = s
            .rows()
            .into_iter()
            .find(|r| r.name == "archive me")
            .unwrap();
        let project = s.daemon.projects()[0].id;
        assert!(s.daemon.archived(project).is_empty());

        s.daemon.archive(row.id).unwrap();
        let offered = s.daemon.archived(project);
        assert_eq!(offered.len(), 1, "{offered:?}");
        assert_eq!(
            (offered[0].id.as_str(), offered[0].title.as_str()),
            ("bbb", "archive me")
        );
        assert_eq!(s.rows().len(), 1);

        s.daemon.unarchive(project, "bbb").unwrap();
        let names: Vec<_> = s.rows().into_iter().map(|r| r.name).collect();
        assert_eq!(
            names.len(),
            2,
            "it is a row again without waiting: {names:?}"
        );
        assert!(names.contains(&"archive me".to_string()));
        assert!(s.daemon.archived(project).is_empty());
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 2, "and it stays");

        // Gone from the shelf in the meantime: said, not guessed at.
        assert!(s.daemon.unarchive(project, "bbb").is_err());
        s.clean_up();
    }

    /// The creation time of this very process, as the CLI would have recorded it.
    #[cfg(windows)]
    fn own_start() -> u64 {
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut a, mut b, mut c) = (zero, zero, zero, zero);
        // SAFETY: the pseudo-handle for this process needs no closing, and the
        // four out-parameters are live locals.
        let ok =
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut a, &mut b, &mut c) };
        assert_ne!(ok, 0);
        u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime)
    }

    #[cfg(windows)]
    #[test]
    fn an_entry_whose_id_now_belongs_to_another_program_is_not_open_elsewhere() {
        let s = Setup::new("reused-id");
        s.write("live", "closed hard last week");
        std::fs::create_dir_all(s.config.join("sessions")).unwrap();
        let entry = |start: u64| {
            format!(
                "{{\"pid\":{},\"sessionId\":\"live\",\"procStart\":\"{start}\"}}",
                std::process::id()
            )
        };
        let path = s.config.join("sessions").join("1.json");

        // The id is running, but it was started long after the entry says.
        std::fs::write(&path, entry(1)).unwrap();
        s.daemon.scan_conversations();
        assert_eq!(s.rows()[0].status, status::PAST);

        // The same id and the start time it really has: genuinely open.
        std::fs::write(&path, entry(own_start())).unwrap();
        s.daemon.scan_conversations();
        assert_eq!(s.rows()[0].status, status::ELSEWHERE);
        s.clean_up();
    }

    #[test]
    fn a_put_away_conversation_its_live_process_writes_again_stays_hidden() {
        let s = Setup::new("regrown");
        s.write("live", "archived while open");
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 1);

        // Put away by the archive tool: the transcript leaves the folder.
        let kept = std::fs::read(s.transcripts().join("live.jsonl")).unwrap();
        std::fs::remove_file(s.transcripts().join("live.jsonl")).unwrap();
        s.daemon.scan_conversations();
        assert!(s.rows().is_empty());

        // The CLI, still running, writes it again.
        std::fs::create_dir_all(s.config.join("sessions")).unwrap();
        std::fs::write(
            s.config.join("sessions").join("1.json"),
            format!("{{\"pid\":{},\"sessionId\":\"live\"}}", std::process::id()),
        )
        .unwrap();
        std::fs::write(s.transcripts().join("live.jsonl"), &kept).unwrap();
        s.daemon.scan_conversations();
        assert!(s.rows().is_empty(), "{:?}", s.rows());

        // Once nothing has it open, the file is an ordinary saved conversation.
        std::fs::remove_file(s.config.join("sessions").join("1.json")).unwrap();
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 1);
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

    #[test]
    fn a_conversation_the_cli_parked_in_a_background_job_is_one_row_not_two() {
        let s = Setup::new("parked");
        s.write("parent", "the original");
        s.write("child", "the original");
        std::fs::create_dir_all(s.config.join("sessions")).unwrap();
        let me = std::process::id();
        std::fs::write(
            s.config.join("sessions").join("1.json"),
            format!(r#"{{"pid":{me},"sessionId":"parent","parkedJobId":"job1"}}"#),
        )
        .unwrap();
        std::fs::write(
            s.config.join("sessions").join("2.json"),
            format!(r#"{{"pid":{me},"sessionId":"child","jobId":"job1","kind":"bg"}}"#),
        )
        .unwrap();
        s.daemon.scan_conversations();

        let rows = s.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].status, status::ELSEWHERE);
        // And scanning again does not bring the job back as a row of its own.
        s.daemon.scan_conversations();
        assert_eq!(s.rows().len(), 1);
        s.clean_up();
    }

    #[test]
    fn a_job_that_outlives_its_parent_still_makes_the_parent_open_elsewhere() {
        let s = Setup::new("orphan");
        s.write("parent", "the original");
        s.write("child", "the original");
        std::fs::create_dir_all(s.config.join("sessions")).unwrap();
        // The parent's own process has gone; the job it parked is this one.
        std::fs::write(
            s.config.join("sessions").join("1.json"),
            r#"{"pid":4000000000,"sessionId":"parent","parkedJobId":"job1"}"#,
        )
        .unwrap();
        std::fs::write(
            s.config.join("sessions").join("2.json"),
            format!(
                r#"{{"pid":{},"sessionId":"child","jobId":"job1","kind":"bg"}}"#,
                std::process::id()
            ),
        )
        .unwrap();
        s.daemon.scan_conversations();

        let rows = s.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            rows[0].status,
            status::ELSEWHERE,
            "picking the parent up now would be a second copy of live work"
        );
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
            agent_flag: None,
            positional_prompt: false,
            asks_about_new_directories: false,
            extra_args: if cfg!(windows) {
                &["-NoProfile", "-Command", "Start-Sleep -Seconds 30"]
            } else {
                &["-c", "sleep 30"]
            },
        }
    }

    /// A harness whose program ends at once, so a session finishes by itself.
    fn quick() -> wf_agent::harness::Harness {
        wf_agent::harness::Harness {
            extra_args: if cfg!(windows) {
                &["-NoProfile", "-Command", "exit 0"]
            } else {
                &["-c", "exit 0"]
            },
            ..steady()
        }
    }

    fn started(s: &Setup, harness: &wf_agent::harness::Harness) -> (EntityId, String) {
        let id = s
            .daemon
            .start_agent_with(harness, s.project, None, "do the thing".into())
            .expect("started");
        let uuid = s
            .daemon
            .agents
            .lock()
            .unwrap()
            .get(&id)
            .unwrap()
            .uuid
            .clone();
        (id, uuid)
    }

    fn has_row(s: &Setup, id: EntityId) -> bool {
        s.rows().iter().any(|r| r.id == id)
    }

    fn wait_until_finished(s: &Setup, id: EntityId) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < until {
            if s.rows()
                .iter()
                .any(|r| r.id == id && r.status == status::TERMINATED)
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("the session never finished: {:?}", s.rows());
    }

    #[test]
    fn a_finished_session_goes_when_its_conversation_is_archived() {
        let s = Setup::new("archived-session");
        let (id, uuid) = started(&s, &quick());
        wait_until_finished(&s, id);
        // The CLI wrote a transcript while it ran; the scan sees it.
        s.write(&uuid, "do the thing");
        s.daemon.scan_conversations();
        assert!(has_row(&s, id), "still there while its conversation is");

        // Archiving moves the file out of the folder.
        std::fs::remove_file(s.transcripts().join(format!("{uuid}.jsonl"))).unwrap();
        s.daemon.scan_conversations();
        assert!(!has_row(&s, id), "{:?}", s.rows());
        assert!(
            !s.daemon.agents.lock().unwrap().contains_key(&id),
            "and nothing is left holding it"
        );
        s.clean_up();
    }

    #[test]
    fn a_finished_session_that_never_saved_anything_keeps_its_row() {
        let s = Setup::new("never-saved");
        let (id, _) = started(&s, &quick());
        wait_until_finished(&s, id);
        s.daemon.scan_conversations();
        s.daemon.scan_conversations();
        assert!(
            has_row(&s, id),
            "its last screen is the only record of why it ended"
        );
        s.clean_up();
    }

    #[test]
    fn renaming_a_running_session_renames_its_row() {
        let s = Setup::new("renamed-running");
        let (id, uuid) = started(&s, &steady());
        s.write(&uuid, "do the thing");
        s.daemon.scan_conversations();
        let before = s.rows().into_iter().find(|r| r.id == id).unwrap().name;
        assert_ne!(before, "A better name");

        let path = s.transcripts().join(format!("{uuid}.jsonl"));
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("\n{\"type\":\"custom-title\",\"customTitle\":\"A better name\"}\n");
        std::fs::write(&path, text).unwrap();
        s.daemon.scan_conversations();
        let after = s.rows().into_iter().find(|r| r.id == id).unwrap().name;
        assert_eq!(after, "A better name");
        s.clean_up();
    }

    #[test]
    fn a_running_session_is_never_dropped_for_its_transcript_moving() {
        let s = Setup::new("running-kept");
        let (id, uuid) = started(&s, &steady());
        s.write(&uuid, "do the thing");
        s.daemon.scan_conversations();
        std::fs::remove_file(s.transcripts().join(format!("{uuid}.jsonl"))).unwrap();
        s.daemon.scan_conversations();
        assert!(has_row(&s, id), "a live conversation is not archived");
        s.clean_up();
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
    fn picking_one_up_in_an_archived_project_takes_it_out_of_the_archive() {
        let s = Setup::new("pickup-archived");
        s.write("aaa", "carry on with this");
        s.daemon.scan_conversations();
        let saved = s.rows().remove(0);
        s.daemon
            .past
            .lock()
            .unwrap()
            .get_mut(&saved.id)
            .unwrap()
            .harness = steady();
        // Marked by hand, not by `archive_project`, which would put this
        // conversation away too: a conversation can still be listed under an
        // archived project when another window had it open at the time.
        s.daemon.set_archived(s.project, true);

        s.daemon.start_again(saved.id).expect("picked up");
        assert!(!s.daemon.project_row_of(s.project).unwrap().archived);
        s.clean_up();
    }

    #[test]
    fn bringing_a_conversation_back_takes_its_project_out_of_the_archive() {
        let s = Setup::new("unarchive-project");
        s.write("aaa", "archive me");
        s.daemon.scan_conversations();
        s.daemon.archive_project(s.project, true).unwrap();
        assert!(s.daemon.project_row_of(s.project).unwrap().archived);
        assert_eq!(s.daemon.archived(s.project).len(), 1);

        s.daemon.unarchive(s.project, "aaa").unwrap();
        assert!(!s.daemon.project_row_of(s.project).unwrap().archived);
        s.clean_up();
    }

    /// Two accounts, each with a history for the same folder, and a file that
    /// binds the folder to one of them.
    struct Accounts {
        base: PathBuf,
        file: PathBuf,
        folder: PathBuf,
        daemon: Arc<Daemon>,
        project: EntityId,
    }

    impl Accounts {
        fn new(name: &str, bound_to: &str) -> Accounts {
            let base = std::env::temp_dir().join(format!("wf-acct-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let folder = base.join("work");
            std::fs::create_dir_all(&folder).unwrap();
            let folder = crate::projects::tidy(&folder).unwrap();
            let file = base.join("accounts.json");
            let a = Accounts {
                base: base.clone(),
                file: file.clone(),
                folder: folder.clone(),
                daemon: Daemon::new(),
                project: EntityId(0),
            };
            for id in ["merger", "personal"] {
                a.write(
                    id,
                    &format!("{id}-conversation"),
                    &format!("a task for {id}"),
                );
            }
            a.bind(bound_to);
            a.daemon.with_state_dir(base.join("state"));
            a.daemon.with_accounts_file(file);
            let project = a.daemon.add_project(&folder).expect("a project");
            Accounts { project, ..a }
        }

        fn dir(&self, id: &str) -> PathBuf {
            self.base.join("accounts").join(id)
        }

        fn write(&self, account: &str, id: &str, prompt: &str) {
            let dir = self
                .dir(account)
                .join("projects")
                .join(conversations::slug(&self.folder.display().to_string()));
            std::fs::create_dir_all(&dir).unwrap();
            let line = format!(
                "{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{prompt}\"}}}}"
            );
            std::fs::write(dir.join(format!("{id}.jsonl")), line).unwrap();
        }

        /// Write the accounts file, binding the folder to `id`.
        fn bind(&self, id: &str) {
            // An empty id binds nothing at all.
            let binding = if id.is_empty() {
                String::new()
            } else {
                format!(
                    "{{\"path\":{},\"id\":\"{id}\"}}",
                    serde_json::to_string(&self.folder.display().to_string()).unwrap()
                )
            };
            let text = format!(
                "\u{feff}{{\"default\":\"personal\",\"accounts\":[{{\"id\":\"merger\",\"configDir\":{}}},{{\"id\":\"personal\",\"configDir\":{}}}],\"bindings\":[{binding}]}}",
                serde_json::to_string(&self.dir("merger").display().to_string()).unwrap(),
                serde_json::to_string(&self.dir("personal").display().to_string()).unwrap(),
            );
            std::fs::write(&self.file, text).unwrap();
        }

        fn names(&self) -> Vec<String> {
            self.daemon.with_world(|entities| {
                entities
                    .iter()
                    .filter_map(|e| match e {
                        Entity::Session(s) => Some(s.name.clone()),
                        _ => None,
                    })
                    .collect()
            })
        }

        fn project_row(&self) -> Project {
            self.daemon
                .project_row_of(self.project)
                .expect("the project")
        }

        fn clean_up(&self) {
            self.daemon.shutdown();
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn a_project_lists_the_conversations_of_the_account_its_folder_is_bound_to() {
        let a = Accounts::new("bound", "merger");
        assert_eq!(a.project_row().account, "merger");
        assert!(!a.project_row().pinned);
        assert_eq!(a.names(), ["a task for merger"], "and not the other's");
        a.clean_up();
    }

    #[test]
    fn an_unbound_folder_gets_the_default_account() {
        let a = Accounts::new("default", "");
        assert_eq!(a.project_row().account, "personal");
        assert_eq!(a.names(), ["a task for personal"]);
        a.clean_up();
    }

    #[test]
    fn editing_the_accounts_file_moves_a_project_without_a_restart() {
        let a = Accounts::new("edit", "merger");
        assert_eq!(a.names(), ["a task for merger"]);
        a.bind("personal");
        a.daemon.scan_conversations();
        assert_eq!(a.project_row().account, "personal");
        assert_eq!(a.names(), ["a task for personal"]);
        a.clean_up();
    }

    #[test]
    fn a_chosen_account_is_kept_when_the_file_says_otherwise() {
        let a = Accounts::new("pin", "merger");
        a.daemon
            .choose_account(a.project, Some("personal"))
            .expect("a known account");
        assert_eq!(a.names(), ["a task for personal"], "the list moved at once");
        assert!(a.project_row().pinned);

        a.bind("merger");
        a.daemon.scan_conversations();
        assert_eq!(
            a.project_row().account,
            "personal",
            "a choice outlasts the file"
        );

        // Handing it back follows the file again.
        a.daemon.choose_account(a.project, None).expect("unpinned");
        assert_eq!(a.project_row().account, "merger");
        assert!(!a.project_row().pinned);
        assert_eq!(a.names(), ["a task for merger"]);
        a.clean_up();
    }

    #[test]
    fn an_account_the_file_does_not_have_is_refused_by_name() {
        let a = Accounts::new("typo", "merger");
        let refused = a
            .daemon
            .choose_account(a.project, Some("mergr"))
            .expect_err("no such account");
        assert!(
            refused.contains("mergr") && refused.contains("merger"),
            "{refused}"
        );
        assert_eq!(a.project_row().account, "merger", "and nothing moved");
        a.clean_up();
    }

    #[test]
    fn a_session_is_launched_as_its_projects_account() {
        let a = Accounts::new("env", "merger");
        let (set, unset) = a.daemon.account_env(a.project);
        assert!(unset.is_empty());
        assert_eq!(
            set,
            [(
                "CLAUDE_CONFIG_DIR".to_string(),
                a.dir("merger").display().to_string()
            )]
        );
        a.clean_up();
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
