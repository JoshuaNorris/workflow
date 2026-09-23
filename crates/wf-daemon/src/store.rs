//! What survives the daemon: the projects, and the checkouts under them.
//!
//! One JSON document, rewritten whole (L2 D3). Not SQLite, and not `redb`
//! either: the thing being kept is a few dozen rows that change when a person
//! adds a project or a task is cut or put away — a file you can open, read and
//! fix by hand is worth more here than a query planner.
//!
//! **Sessions are not in it.** They do not outlive the daemon that started
//! them (the overview, Josh's answer 2), so writing them down would only
//! produce rows for processes that are gone. The one thing about them that is
//! kept is the id counter, so a restarted daemon never hands out an id a client
//! still remembers on a fold or a selection.
//!
//! **No debounce, against the plan.** D3 asked for a ~250ms coalescing flush,
//! sized for nebula's store, which also holds every session's status and so
//! writes on every flip of a dot. Ours changes when a person adds a project, or
//! when a checkout appears or goes — a handful of times an hour, never in a
//! burst a timer would collapse. A timer would be machinery with no load to
//! justify it, and it would put the one thing that must survive a crash behind
//! a quarter-second window.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use wf_core::proto::{Entity, Project, Worktree};

/// What the file holds. `version` is here for the migration we have not needed
/// yet: a reader that meets a number it does not know starts empty rather than
/// guessing, which is the safe direction when the alternative is misreading
/// whether a checkout is ours to remove.
pub const VERSION: u32 = 1;

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Saved {
    pub version: u32,
    /// The last id handed out; the next one is this plus one. Ids are never
    /// reused across restarts.
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub worktrees: Vec<Worktree>,
}

impl Saved {
    /// The persisted half of a world: what it holds, minus its sessions.
    pub fn of(next_id: u64, entities: &[Entity]) -> Saved {
        let mut saved = Saved {
            version: VERSION,
            next_id,
            projects: Vec::new(),
            worktrees: Vec::new(),
        };
        for entity in entities {
            match entity {
                Entity::Project(p) => saved.projects.push(p.clone()),
                Entity::Worktree(w) => saved.worktrees.push(w.clone()),
                Entity::Session(_) => {}
            }
        }
        saved
    }

    /// Dropped on the way in: a checkout whose project is no longer in the
    /// file. Nothing can reach it and nothing would ever sweep it up, so it
    /// would sit in the tree under no parent for ever.
    fn tidy(mut self) -> Saved {
        let projects: Vec<_> = self.projects.iter().map(|p| p.id).collect();
        self.worktrees.retain(|w| projects.contains(&w.project));
        self.next_id = self
            .next_id
            .max(self.projects.iter().map(|p| p.id.0).max().unwrap_or(0))
            .max(self.worktrees.iter().map(|w| w.id.0).max().unwrap_or(0));
        self
    }
}

/// Where the tree is kept between runs.
pub trait Store: Send + Sync {
    fn load(&self) -> Saved;
    fn save(&self, saved: &Saved);
}

/// A daemon that remembers nothing — the tests that are not about memory, and
/// a second daemon inside one process.
pub struct Nowhere;

impl Store for Nowhere {
    fn load(&self) -> Saved {
        Saved::default()
    }

    fn save(&self, _saved: &Saved) {}
}

/// One JSON document at a path.
pub struct Json {
    path: PathBuf,
}

impl Json {
    pub fn at(path: impl Into<PathBuf>) -> Json {
        Json { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Write it out: a temporary file beside the real one, flushed to the disk,
    /// then a rename over the real one. `fs::rename` replaces on Windows as
    /// well as on unix, so a reader sees either the old document or the new one
    /// and never half of either.
    ///
    /// The flush is not ceremony. Without it the rename can land before the
    /// bytes do, and a machine that loses power in between comes back to a
    /// truncated document — which is unreadable, which means every project and
    /// every `ours` flag is gone. That is the one loss in this file that cannot
    /// be worked out again.
    fn write(&self, saved: &Saved) -> io::Result<()> {
        use std::io::Write;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(saved).map_err(io::Error::other)?;
        let tmp = self.path.with_extension("json.new");
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &self.path)
    }

    /// A document we cannot read is moved aside rather than overwritten. It is
    /// the only record of which checkouts are ours to remove, and a person who
    /// hand-edited it into a syntax error should be able to see what they did.
    fn set_aside(&self, why: &str) {
        let spoiled = self.path.with_extension("json.unreadable");
        let moved = std::fs::rename(&self.path, &spoiled);
        // Said exactly: a message naming a file that is not there sends someone
        // looking for the wrong thing, and if the move failed the original is
        // still where it was and the next save will go over it.
        match moved {
            Ok(()) => crate::log(format_args!(
                "could not read {} ({why}); it is now {} and this daemon starts empty",
                self.path.display(),
                spoiled.display()
            )),
            Err(e) => crate::log(format_args!(
                "could not read {} ({why}), and could not move it aside either ({e}); \
                 this daemon starts empty and will write over it",
                self.path.display()
            )),
        }
    }
}

impl Store for Json {
    fn load(&self) -> Saved {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            // Nothing written yet is the normal first run.
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Saved::default(),
            Err(e) => {
                crate::log(format_args!("could not read {}: {e}", self.path.display()));
                return Saved::default();
            }
        };
        match serde_json::from_str::<Saved>(&text) {
            Ok(saved) if saved.version == VERSION => saved.tidy(),
            Ok(saved) => {
                let why = format!("it is version {}, and we read {VERSION}", saved.version);
                self.set_aside(&why);
                Saved::default()
            }
            Err(e) => {
                self.set_aside(&e.to_string());
                Saved::default()
            }
        }
    }

    fn save(&self, saved: &Saved) {
        if let Err(e) = self.write(saved) {
            // Worth a line, and not worth stopping for: the daemon in front of
            // you still works, and what is lost is what the next one would have
            // remembered.
            crate::log(format_args!("could not save {}: {e}", self.path.display()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_core::proto::EntityId;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn project(id: u64, name: &str) -> Project {
        Project {
            id: EntityId(id),
            name: name.into(),
            path: format!("/code/{name}"),
        }
    }

    fn worktree(id: u64, project: u64, ours: bool) -> Worktree {
        Worktree {
            id: EntityId(id),
            project: EntityId(project),
            name: "feat/x".into(),
            path: "/code/p-worktrees/feat-x".into(),
            ours,
        }
    }

    fn some() -> Saved {
        Saved {
            version: VERSION,
            next_id: 9,
            projects: vec![project(1, "workflow")],
            worktrees: vec![worktree(2, 1, true)],
        }
    }

    #[test]
    fn what_was_written_is_what_comes_back() {
        let store = Json::at(dir("round-trip").join("state.json"));
        store.save(&some());
        assert_eq!(store.load(), some());
    }

    #[test]
    fn whether_a_checkout_is_ours_survives_the_round_trip() {
        // The one field in the file that decides whether something on disk may
        // be removed. It is worth a test of its own.
        let store = Json::at(dir("ours").join("state.json"));
        let mut saved = some();
        saved.worktrees.push(worktree(3, 1, false));
        store.save(&saved);
        let back = store.load();
        assert_eq!(
            back.worktrees.iter().map(|w| w.ours).collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn nothing_written_yet_is_an_empty_tree_not_an_error() {
        let store = Json::at(dir("fresh").join("state.json"));
        assert_eq!(store.load(), Saved::default());
    }

    #[test]
    fn a_document_we_cannot_read_is_moved_aside_and_the_daemon_starts_empty() {
        let path = dir("broken").join("state.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{ this is not json").unwrap();
        let store = Json::at(&path);
        assert_eq!(store.load(), Saved::default());
        assert!(
            !path.exists(),
            "the unreadable one is not left where it was"
        );
        assert!(path.with_extension("json.unreadable").exists());
    }

    #[test]
    fn a_version_we_do_not_read_is_moved_aside_rather_than_guessed_at() {
        let path = dir("version").join("state.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, br#"{"version":99,"projects":[]}"#).unwrap();
        assert_eq!(Json::at(&path).load(), Saved::default());
        assert!(path.with_extension("json.unreadable").exists());
    }

    #[test]
    fn a_checkout_whose_project_is_gone_is_dropped_on_the_way_in() {
        let store = Json::at(dir("orphan").join("state.json"));
        let mut saved = some();
        saved.worktrees.push(worktree(7, 404, true));
        store.save(&saved);
        assert_eq!(store.load().worktrees.len(), 1);
    }

    #[test]
    fn the_id_counter_never_goes_backwards_over_a_row_that_is_there() {
        // A hand-edited file with a counter below a row's id would hand out an
        // id that is already taken, and two entities would share a key.
        let store = Json::at(dir("ids").join("state.json"));
        let mut saved = some();
        saved.next_id = 0;
        store.save(&saved);
        assert_eq!(store.load().next_id, 2);
    }

    #[test]
    fn it_is_a_document_a_person_can_read() {
        let store = Json::at(dir("readable").join("state.json"));
        store.save(&some());
        let text = std::fs::read_to_string(store.path()).unwrap();
        assert!(text.contains("\n  \"projects\""), "{text}");
        assert!(text.contains("workflow"), "{text}");
    }

    #[test]
    fn a_rewrite_leaves_no_temporary_file_behind() {
        let store = Json::at(dir("tmp").join("state.json"));
        store.save(&some());
        store.save(&some());
        let left: Vec<_> = std::fs::read_dir(store.path().parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["state.json"]);
    }
}
