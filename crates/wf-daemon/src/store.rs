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
use std::time::Duration;

use serde::{Deserialize, Serialize};

use wf_core::proto::{Entity, Project, Worktree};

/// What the file holds. `version` is here for the migration we have not needed
/// yet: a reader that meets a number it does not know starts empty rather than
/// guessing, which is the safe direction when the alternative is misreading
/// whether a checkout is ours to remove.
pub const VERSION: u32 = 1;

/// How many goes a step of the save gets, and how long between them.
///
/// Antivirus and the Windows search indexer open a file the moment it is
/// written and hold it for an instant, and while they do, creating the
/// temporary one or renaming it over the document is refused; D3 calls this
/// one "real, intermittent, maddening". Five attempts, 20ms, 40ms, 60ms and
/// 80ms apart, is a fifth of a second at worst — short enough to spend on the
/// thread a person is waiting on, long enough for a scanner that is going to
/// let go to have let go. The worktree removal in `wf-agent` waits ten times
/// as long for the same class of problem and can afford to; nobody is holding
/// a frame while that one runs.
const RETRIES: usize = 5;
const BACKOFF: Duration = Duration::from_millis(20);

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
    /// The conversations marked as waiting, by the CLI's id for them. Sessions
    /// are not kept, but the mark is a choice somebody made about a
    /// conversation, which is on disk and comes back as a row.
    #[serde(default)]
    pub waiting: Vec<String>,
    /// The conversations muted, by the same id. Read by more than the daemon:
    /// the hook that plays the finish sound looks a session up here by the id
    /// Claude Code hands it, and stays quiet for one it finds.
    #[serde(default)]
    pub muted: Vec<String>,
}

impl Saved {
    /// The persisted half of a world: what it holds, minus its sessions.
    pub fn of(next_id: u64, entities: &[Entity]) -> Saved {
        let mut saved = Saved {
            version: VERSION,
            next_id,
            projects: Vec::new(),
            worktrees: Vec::new(),
            waiting: Vec::new(),
            muted: Vec::new(),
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
    ///
    /// The two steps a virus scanner can refuse — placing the temporary file
    /// and renaming it over the document — are each given a few goes (see
    /// [`keep_trying`]), and whatever happens the temporary one does not
    /// outlive the attempt.
    fn write(&self, saved: &Saved) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            // Ours alone (T38): the document below is every project path on
            // this machine and every checkout we claim to have cut, and a
            // daemon started by hand is the one path that reaches this
            // without the app having made the directory first.
            wf_core::dirs::private_dir(dir)?;
        }
        let text = serde_json::to_string_pretty(saved).map_err(io::Error::other)?;
        let tmp = self.path.with_extension("json.new");
        let landed = self.lay_down(&tmp, &text).and_then(|()| {
            self.keep_a_generation();
            keep_trying(|| std::fs::rename(&tmp, &self.path))
        });
        if landed.is_err() {
            // Not tidiness. A temporary one left behind is the file the next
            // save has to create over, and the handle a scanner that has just
            // noticed it will be holding — so a failure now makes the next one
            // likelier, which is the wrong direction.
            let _ = std::fs::remove_file(&tmp);
        }
        landed
    }

    /// The bytes on the disk under a name nothing reads, flushed, and the
    /// handle closed — the rename that follows must not be racing our own
    /// writing.
    fn lay_down(&self, tmp: &Path, text: &str) -> io::Result<()> {
        use std::io::Write;
        let mut file = keep_trying(|| std::fs::File::create(tmp))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()
    }

    /// The document we are about to replace, kept as the one generation there
    /// is. [`Json::set_aside`] does not cover this: it fires on the *read*
    /// path, for a document we could not parse or whose version we do not know,
    /// so it is forensics for a file somebody hand-edited and never recovery
    /// for a well-formed one we wrote over.
    ///
    /// **Copied rather than renamed.** A rename would leave a moment with no
    /// `state.json` at all, and if the landing then failed we would have traded
    /// the live document for a copy of it. A few kilobytes cost nothing and the
    /// original stays where it is until the rename replaces it.
    ///
    /// A failure here is worth a line and no more. What a save carries is the
    /// delta — the project just added, the `ours` flag just cut — and refusing
    /// to write it because the previous one could not be copied would lose
    /// exactly the thing we were trying to keep.
    fn keep_a_generation(&self) {
        let previous = self.path.with_extension("json.bak");
        match std::fs::copy(&self.path, &previous) {
            Ok(_) => {}
            // Nothing there yet is the normal first save.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => crate::log(format_args!(
                "could not keep {} as {} ({e}); this save has nothing behind it",
                self.path.display(),
                previous.display()
            )),
        }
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

/// A few goes at something the file system may refuse for a moment.
///
/// `PermissionDenied` and nothing else: it is the answer a scanner holding our
/// file gives, and it is also the answer a directory we genuinely may not write
/// gives. The difference is that the second says it again every time, so a
/// real permission problem still fails and still says so — a fifth of a second
/// later, and with its own error rather than one we made up.
fn keep_trying<T>(mut go: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut last = go();
    for attempt in 1..RETRIES {
        match &last {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                std::thread::sleep(BACKOFF * attempt as u32);
                last = go();
            }
            _ => break,
        }
    }
    last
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
            isolated: false,
            account: String::new(),
            pinned: false,
            later: false,
            archived: false,
            priority: false,
            muted: false,
            elsewhere: 0,
            agent: String::new(),
            home: String::new(),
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
            waiting: vec!["0a1b".into()],
            muted: vec!["2c3d".into()],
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

    /// What is in the directory the document lives in, in a fixed order — a
    /// leftover temporary file is the thing being looked for, so the answer has
    /// to be the whole list rather than a question about one name.
    fn beside(store: &Json) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(store.path().parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_rewrite_leaves_no_temporary_file_behind() {
        // The `.bak` is the second half of this: the one generation we keep is
        // a file that is meant to be there, and a `.new` is not.
        let store = Json::at(dir("tmp").join("state.json"));
        store.save(&some());
        store.save(&some());
        assert_eq!(beside(&store), ["state.json", "state.json.bak"]);
    }

    #[test]
    fn the_document_a_save_replaced_is_kept_beside_the_new_one() {
        // The only recovery generation there is. What a save carries is the
        // delta, and the one on the read path never fires on a document we
        // wrote ourselves — it is for a file somebody hand-edited.
        let store = Json::at(dir("bak").join("state.json"));
        store.save(&some());
        let mut next = some();
        next.projects.push(project(4, "another"));
        store.save(&next);
        let text = std::fs::read_to_string(store.path().with_extension("json.bak")).unwrap();
        let kept: Saved = serde_json::from_str(&text).expect("a readable previous document");
        assert_eq!(kept, some());
        assert_eq!(store.load(), next, "and the new one is the one in use");
    }

    /// T38. The document is every project path on this machine and every
    /// checkout we claim to have cut; on Linux it and the directory holding
    /// it were readable by every other account until 2026-09-30.
    #[cfg(unix)]
    #[test]
    fn the_saved_tree_lands_in_a_directory_no_other_account_can_enter() {
        use std::os::unix::fs::PermissionsExt;

        let home = dir("private");
        // The mode an earlier run of this app left behind, which is the case
        // that matters: a directory already there keeps what it was made with.
        std::fs::create_dir_all(&home).unwrap();
        std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o755)).unwrap();
        let store = Json::at(home.join("state.json"));
        store.save(&some());
        let mode = std::fs::metadata(&home).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", home.display());
    }

    #[test]
    fn a_save_that_cannot_land_leaves_no_temporary_file_behind() {
        // Made to fail at the rename by putting a directory where the document
        // goes. The leftover would matter: it is what the next save has to
        // create over, and the handle a scanner would be holding by then.
        let home = dir("stuck");
        let path = home.join("state.json");
        std::fs::create_dir_all(&path).unwrap();
        let store = Json::at(&path);
        store.save(&some());
        assert_eq!(beside(&store), ["state.json"]);
    }

    #[test]
    fn a_file_something_is_holding_for_a_moment_is_tried_again() {
        // Without the loop this is one go and a lost save, which is how a
        // scanner that had the file open for 30ms costs someone the project
        // they just added.
        let goes = std::cell::Cell::new(0);
        let held = keep_trying(|| {
            goes.set(goes.get() + 1);
            if goes.get() < 3 {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the file is open in another program",
                ))
            } else {
                Ok(())
            }
        });
        assert!(held.is_ok());
        assert_eq!(goes.get(), 3);
    }

    #[test]
    fn one_that_never_lets_go_is_given_up_on_rather_than_waited_out() {
        let goes = std::cell::Cell::new(0);
        let never: io::Result<()> = keep_trying(|| {
            goes.set(goes.get() + 1);
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        });
        assert_eq!(
            never.map_err(|e| e.kind()),
            Err(io::ErrorKind::PermissionDenied)
        );
        assert_eq!(goes.get(), RETRIES, "a bounded wait, not a stuck daemon");
    }

    #[test]
    fn a_failure_that_is_not_a_scanner_is_not_waited_on_at_all() {
        // A directory we may not write answers the same way every time, and
        // sleeping over it would only make the complaint late.
        let goes = std::cell::Cell::new(0);
        let gone: io::Result<()> = keep_trying(|| {
            goes.set(goes.get() + 1);
            Err(io::Error::from(io::ErrorKind::NotFound))
        });
        assert!(gone.is_err());
        assert_eq!(goes.get(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn the_save_itself_goes_through_the_waiting() {
        // A directory where the temporary file goes is refused with the same
        // `PermissionDenied` a scanner gives, and it is the only way to hold
        // that name shut from inside a test. What this pins is the wiring:
        // without the retry around the create, the save is back at once.
        let home = dir("held");
        std::fs::create_dir_all(home.join("state.json.new")).unwrap();
        let store = Json::at(home.join("state.json"));
        let started = std::time::Instant::now();
        store.save(&some());
        assert!(started.elapsed() >= BACKOFF, "it waited and went again");
        assert!(!store.path().exists(), "and the save did not land");
    }
}
