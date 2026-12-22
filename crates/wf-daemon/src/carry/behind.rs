//! What a moved session left behind, so that it can come back.
//!
//! A move copies unsaved work and leaves the first machine as it was. When the
//! session comes back with that work gone further, the older copies are in its
//! way, and they look like anybody's unsaved work. So a machine a session
//! leaves writes down what each file held as it was packed. A file that still
//! holds exactly that is only the older copy, and may be replaced; one that
//! has been touched since is somebody's work, and stops the move as ever.
//!
//! The note is written in two steps. Packing writes it aside, because the
//! session may yet not arrive; it counts once the session has gone. Coming
//! back uses it up.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::git::Git;
use crate::projects::key;

/// One checkout's unsaved work as it was packed.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Checked {
    pub branch: Option<String>,
    /// What each file held, as git names it; `None` for one that was deleted.
    pub files: BTreeMap<String, Option<String>>,
}

impl Checked {
    pub fn of(git: &Git, branch: Option<String>, paths: &[String]) -> io::Result<Checked> {
        let held = git.holds(paths)?;
        // A name git cannot be asked about is left out, not called deleted.
        let files = paths
            .iter()
            .filter(|p| held.contains_key(*p) || !exists(&git.dir().join(p)))
            .map(|p| (p.clone(), held.get(p).cloned()))
            .collect();
        Ok(Checked { branch, files })
    }

    /// The ones of `unsaved` that nobody has touched since. None at all when
    /// the work comes back on another branch: it is then not the same work
    /// gone further, and what became of this is not known here.
    pub fn untouched(
        &self,
        git: &Git,
        branch: Option<&String>,
        unsaved: &[String],
    ) -> io::Result<BTreeSet<String>> {
        if self.branch.as_ref() != branch {
            return Ok(BTreeSet::new());
        }
        let ours: Vec<String> = unsaved
            .iter()
            .filter(|p| self.files.contains_key(*p))
            .cloned()
            .collect();
        let now = Checked::of(git, None, &ours)?.files;
        Ok(ours
            .into_iter()
            .filter(|p| now.contains_key(p) && now.get(p) == self.files.get(p))
            .collect())
    }
}

/// Everything one conversation left on this machine.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Behind {
    /// By where the checkout is under the project's folder.
    pub checkouts: BTreeMap<String, Checked>,
    /// Files sent one by one, by their levelled path.
    pub files: BTreeMap<String, String>,
}

impl Behind {
    fn at(dir: &Path, id: &str) -> PathBuf {
        dir.join(format!("{id}.json"))
    }

    fn aside(dir: &Path, id: &str) -> PathBuf {
        dir.join(format!("{id}.leaving"))
    }

    /// Write down what is being packed. It does not count until [`left`].
    pub fn leaving(&self, dir: &Path, id: &str) -> io::Result<()> {
        wf_core::dirs::private_dir(dir)?;
        let text = serde_json::to_vec(self).map_err(io::Error::other)?;
        std::fs::write(Behind::aside(dir, id), text)
    }

    /// What this conversation left here, or nothing if it never did or that
    /// cannot be read: then every file counts as touched.
    pub fn read(dir: &Path, id: &str) -> Behind {
        std::fs::read(Behind::at(dir, id))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    /// Whether the file at `path` is still what was sent from here.
    pub fn is_untouched(&self, path: &Path) -> bool {
        self.files.get(&key(path)).is_some_and(|was| {
            prints(&[path.to_path_buf()]).is_ok_and(|now| now.get(&key(path)) == Some(was))
        })
    }
}

/// The session has gone: what was written down as it was packed counts now.
pub fn left(dir: &Path, id: &str) -> io::Result<()> {
    std::fs::rename(Behind::aside(dir, id), Behind::at(dir, id))
}

/// The session is back, and what it left has been dealt with.
pub fn back(dir: &Path, id: &str) {
    let _ = std::fs::remove_file(Behind::at(dir, id));
    let _ = std::fs::remove_file(Behind::aside(dir, id));
}

/// What these files hold, byte for byte, by levelled path.
pub fn prints(paths: &[PathBuf]) -> io::Result<BTreeMap<String, String>> {
    let Some(folder) = paths.iter().find_map(|p| p.parent().filter(|f| f.is_dir())) else {
        return Ok(BTreeMap::new());
    };
    // By their full names: git reads a shorter one from the top of whatever
    // checkout it finds itself in.
    let names: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    let held = Git::at(folder).bytes(&names)?;
    Ok(held
        .into_iter()
        .map(|(name, print)| (key(Path::new(&name)), print))
        .collect())
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}
