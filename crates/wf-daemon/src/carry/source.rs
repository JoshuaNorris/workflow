//! The end a session leaves: working out what belongs to it, and packing that.
//! Nothing here changes a file of the person's.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use wf_agent::conversations::dir_for;
use wf_agent::trust::home_dir;
use wf_core::proto::EntityId;
use wf_core::status;

use super::behind::{self, Behind};
use super::ends::{List, What, HISTORY};
use super::git::Git;
use super::paths::{is_private, joined, under, Origin};
use super::repo::{self, Checkout};
use super::stream::{self, Writer};
use super::wants::{walk, Wants, LARGEST};
use super::{fail, kept};

/// A conversation where it is now.
pub struct Source {
    pub home: PathBuf,
    pub config: PathBuf,
    pub folder: PathBuf,
    pub id: String,
    /// Where this machine writes down what sessions left on it.
    pub behind: PathBuf,
}

/// The files to send one by one, and what is not sent and why.
type Files = (Vec<PathBuf>, Vec<String>);

impl Source {
    /// The conversation behind a session here, if it may be moved now.
    pub(super) fn of(session: EntityId) -> io::Result<Source> {
        let kept = kept::of(session)?;
        if kept.in_checkout {
            return fail(
                "it runs in a checkout of its own, and only a session in the project's own \
                 folder can be moved",
            );
        }
        match kept.status.as_str() {
            status::RUNNING | status::STALLED => {
                return fail("it is still working; let it finish, then move it")
            }
            status::ELSEWHERE => {
                return fail("that conversation is open in another window; close it there first")
            }
            _ => {}
        }
        let source = Source {
            home: home_dir().ok_or_else(|| io::Error::other("there is no home directory"))?,
            config: PathBuf::from(kept.config),
            folder: PathBuf::from(kept.folder),
            id: kept.conversation,
            behind: super::behind_dir(),
        };
        if !source.transcript().is_file() {
            return fail("nothing has been said in it yet, so there is nothing to move");
        }
        Ok(source)
    }

    fn dir(&self) -> PathBuf {
        dir_for(&self.config, &self.folder.to_string_lossy())
    }

    pub(super) fn transcript(&self) -> PathBuf {
        self.dir().join(format!("{}.jsonl", self.id))
    }

    /// It has arrived and is going from here.
    pub fn leave(&self) -> io::Result<()> {
        behind::left(&self.behind, &self.id)
    }

    fn wants(&self) -> Wants {
        Wants::read(&self.transcript(), &self.dir().join(&self.id), &self.home)
    }

    /// The checkouts it worked in: the one the project is in, the ones in the
    /// project's folder its tools were told about, and the ones holding a file
    /// it changed or a folder it worked from.
    pub fn checkouts(&self) -> io::Result<Vec<Checkout>> {
        let wants = self.wants();
        let mut tops = BTreeSet::new();
        let whole = Git::at(&self.folder).top();
        if whole.is_none() {
            for entry in std::fs::read_dir(&self.folder)?.flatten() {
                let path = entry.path();
                if path.join(".git").exists() && wants.mentions(&path) {
                    tops.extend(Git::at(&path).top());
                }
            }
        }
        let folders = wants.folders.iter().map(PathBuf::as_path);
        let files = wants.edited.iter().chain(&wants.named);
        let folders: BTreeSet<&Path> = folders.chain(files.filter_map(|f| f.parent())).collect();
        for folder in folders {
            if folder.is_dir() && under(&self.folder, folder).is_some() {
                tops.extend(Git::at(folder).top());
            }
        }
        let mut found = Vec::new();
        if let Some(top) = &whole {
            tops.remove(top);
            let mut first = repo::describe(&self.folder, top)?;
            first.rel = String::new();
            found.push(first);
        }
        for top in tops {
            found.push(repo::describe(&real(&self.folder), &top)?);
        }
        Ok(found)
    }

    /// The files no checkout's commits or unsaved work will bring.
    fn files(&self, checkouts: &[PathBuf]) -> Files {
        let wants = self.wants();
        let memory = self.dir().join("memory");
        let mut tops: BTreeMap<PathBuf, Option<PathBuf>> = BTreeMap::new();
        let (mut files, mut left) = (Vec::new(), Vec::new());
        let edited = wants.edited.iter().map(|p| (p, true));
        for (path, edited) in edited.chain(wants.named.iter().map(|p| (p, false))) {
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let shown = path.display();
            let parts = under(&self.folder, path)
                .or_else(|| under(&self.home, path))
                .unwrap_or_default();
            if !meta.is_file() || parts.split('/').any(|p| p == ".git") {
                continue;
            }
            if under(&memory, path).is_some() {
                files.push(path.clone());
                continue;
            }
            // A command names a good deal that is nobody's work: only what is
            // in the project or a person's own folders, and not built things.
            let own = !parts.is_empty()
                && !parts.split('/').any(|p| {
                    p.starts_with('.') || ["node_modules", "target", "AppData"].contains(&p)
                });
            let scratch = parts.split('/').any(|p| p == "scratchpad");
            if !edited && !own && !scratch {
                continue;
            }
            let claude = under(&self.home, path).is_some_and(|rel| rel.starts_with(".claude"))
                || under(&self.config, path).is_some();
            if claude {
                left.push(format!("{shown} — part of that machine's own Claude setup"));
                continue;
            }
            let folder = path.parent().unwrap_or(path).to_path_buf();
            let top = tops
                .entry(folder.clone())
                .or_insert_with(|| Git::at(&folder).top());
            if top.as_ref().is_some_and(|top| checkouts.contains(top)) {
                let ignored = Git::at(&folder).ignores(path);
                if !edited || !ignored {
                    continue;
                }
            }
            if is_private(&path.to_string_lossy()) {
                left.push(format!("{shown} — a private file"));
            } else if !edited && meta.len() > LARGEST {
                left.push(format!("{shown} — very large"));
            } else {
                files.push(path.clone());
            }
        }
        (files, left)
    }

    /// Pack everything, calling `ready` once nothing is left that could be a
    /// reason not to: from there on it is only reading files.
    pub fn pack<W: Write>(
        &self,
        checkouts: &[Checkout],
        have: &[Vec<String>],
        scratch: &Path,
        ready: impl FnOnce() -> io::Result<W>,
    ) -> io::Result<()> {
        let none = Vec::new();
        let mut behind = Behind::default();
        let (mut tops, mut sent, mut bundles, mut left) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (n, at) in checkouts.iter().enumerate() {
            let top = joined(&self.folder, &at.rel)
                .and_then(|path| Git::at(&path).top())
                .ok_or_else(|| io::Error::other(format!("{} has gone", at.rel)))?;
            // As it is now, which is what is about to be packed.
            let mut now = repo::describe(&real(&self.folder), &top)?;
            now.rel.clone_from(&at.rel);
            let have = have.get(n).unwrap_or(&none);
            let packed = repo::pack(&top, &now, have, &self.id, n, scratch)?;
            for path in packed.private {
                left.push(format!("{} — a private file", top.join(path).display()));
            }
            bundles.push(packed.bundle);
            sent.push(packed.sent);
            behind.checkouts.insert(at.rel.clone(), packed.held);
            tops.push(top);
        }
        let (files, more) = self.files(&tops);
        left.extend(more);
        behind.files = behind::prints(&files).unwrap_or_default();
        behind.leaving(&self.behind, &self.id)?;
        let dir = self.dir();
        let mut out = Writer::new(ready()?);
        let list = List {
            conversation: self.id.clone(),
            sent,
            left,
        };
        let list = serde_json::to_vec(&list).map_err(io::Error::other)?;
        out.bytes(What::List, &list)?;
        for (n, bundle) in bundles.iter().enumerate() {
            if let Some(bundle) = bundle {
                out.file(What::Bundle(n), bundle)?;
            }
        }
        for path in files {
            let origin = Origin::of(&path, &self.folder, &dir.join("memory"), &self.home);
            let exec = stream::is_executable(&path);
            out.file(What::File { origin, exec }, &path)?;
        }
        for kind in HISTORY {
            for (rel, path) in inside(&self.config.join(kind).join(&self.id)) {
                let kind = kind.to_string();
                out.file(What::History { kind, rel }, &path)?;
            }
        }
        for (rel, path) in inside(&dir.join(&self.id)) {
            out.file(What::Beside(rel), &path)?;
        }
        out.file(What::Transcript, &self.transcript())?;
        out.end()
    }
}

fn real(path: &Path) -> PathBuf {
    crate::projects::tidy(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Every file under a folder, with its place in it.
fn inside(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    walk(dir, &mut |path| {
        if let Some(rel) = under(dir, path) {
            found.push((rel, path.to_path_buf()));
        }
    });
    found
}
