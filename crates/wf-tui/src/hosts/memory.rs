//! What each other machine had the last time it answered, kept on this one
//! (M3.26).
//!
//! Without this, a machine that is down when the app opens is one placeholder
//! row: nothing on this side knew what it had. With it, the app lists what the
//! machine had last time straight away, drawn as not live until it answers,
//! and switching to a box always shows something real.
//!
//! One file per machine, `hosts/<name>.json` in the data directory, written by
//! [`keeper`] at most about once a second however often the machine's rows
//! change. A file that cannot be read, including one written by a build that
//! spoke a different wire, is the same as no file: nothing is remembered and
//! the machine's rows arrive when it answers, as they always did.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::model::world::Remembered;

/// How long changes are gathered before they are written. A session that is
/// working changes its row every few seconds, and a rename-into-place per
/// change would be wasted work; a second is short enough that quitting the
/// app loses nothing anybody would miss.
pub const GATHER: Duration = Duration::from_secs(1);

/// Where the machines' files are kept.
pub fn dir() -> PathBuf {
    wf_core::dirs::data_dir().join("hosts")
}

fn path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

/// What `name` had the last time it was written down, if anything usable was.
pub fn load(dir: &Path, name: &str) -> Option<Remembered> {
    let text = std::fs::read_to_string(path(dir, name)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Write down what `name` has, whole or not at all: to a file beside it, then
/// renamed over it, so a crash mid-write leaves the last good copy.
pub fn save(dir: &Path, name: &str, kept: &Remembered) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text = serde_json::to_string(kept).map_err(io::Error::other)?;
    let tmp = dir.join(format!("{name}.json.tmp"));
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path(dir, name))
}

/// Something to hand each machine's rows to, which writes them down on a
/// thread of its own: the app's loop never waits on the disk.
///
/// The first change starts a [`GATHER`]-long wait; whatever else arrives in
/// it replaces what was waiting for the same machine; then each machine's
/// latest is written once. When the app lets go of it, what is still waiting
/// is written before the thread ends.
pub fn keeper(dir: PathBuf) -> impl FnMut(String, Remembered) {
    let (tx, rx) = mpsc::channel::<(String, Remembered)>();
    std::thread::Builder::new()
        .name("host-memory".into())
        .spawn(move || gather(&dir, &rx))
        .expect("a thread for writing down the other machines' rows");
    move |name, kept| {
        // The thread only ends when this end is dropped.
        let _ = tx.send((name, kept));
    }
}

fn gather(dir: &Path, rx: &mpsc::Receiver<(String, Remembered)>) {
    let mut waiting: BTreeMap<String, Remembered> = BTreeMap::new();
    while let Ok((name, kept)) = rx.recv() {
        waiting.insert(name, kept);
        let due = Instant::now() + GATHER;
        let mut open = true;
        while open {
            let left = due.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok((name, kept)) => {
                    waiting.insert(name, kept);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Err(mpsc::RecvTimeoutError::Disconnected) => open = false,
            }
        }
        for (name, kept) in std::mem::take(&mut waiting) {
            // A disk that will not take it costs only the head start next
            // time; there is nobody to tell from here.
            let _ = save(dir, &name, &kept);
        }
        if !open {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_core::proto::{Entity, EntityId, Project};

    fn scratch(what: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-memory-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn kept(name: &str) -> Remembered {
        Remembered {
            entities: vec![Entity::Project(Project {
                id: EntityId(1),
                name: name.into(),
                path: "/home/josh/app".into(),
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
            })],
            order: vec![EntityId(1)],
        }
    }

    #[test]
    fn what_is_written_down_reads_back() {
        let dir = scratch("roundtrip");
        assert_eq!(load(&dir, "box"), None, "nothing kept yet");
        save(&dir, "box", &kept("app")).unwrap();
        assert_eq!(load(&dir, "box"), Some(kept("app")));
        save(&dir, "box", &kept("renamed")).unwrap();
        assert_eq!(load(&dir, "box"), Some(kept("renamed")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_nothing_remembered() {
        let dir = scratch("garbage");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("box.json"), "{ not this").unwrap();
        assert_eq!(load(&dir, "box"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_keeper_writes_the_latest_and_finishes_when_let_go() {
        let dir = scratch("keeper");
        let mut keep = keeper(dir.clone());
        keep("box".into(), kept("first"));
        keep("box".into(), kept("second"));
        drop(keep);
        // Let go of, it writes what was waiting and ends; give it the time.
        let until = Instant::now() + GATHER * 5;
        while load(&dir, "box").is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(load(&dir, "box"), Some(kept("second")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
