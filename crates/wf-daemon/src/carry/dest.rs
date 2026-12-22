//! The end a session arrives at.
//!
//! **It looks at everything before it changes anything.** Whatever is in the
//! way is a reason to stop, all of it said at once. Only files from outside
//! the project are softer: one that is already there and different is left as
//! it is and named, because the project does not depend on it and a whole move
//! should not.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use wf_agent::accounts::Registry;
use wf_agent::conversations::{self, can_receive, dir_for, receive};
use wf_agent::trust::home_dir;

use super::behind::{self, Behind};
use super::ends::{projects, List, TakenIn, What, Where, HISTORY};
use super::fail;
use super::paths::joined;
use super::repo::{self, Checkout};
use super::stream;
use crate::contain;

/// How many things in the way are named before the rest are counted.
const NAMED: usize = 8;

/// The project a conversation is going to.
pub struct Dest {
    pub home: PathBuf,
    pub config: PathBuf,
    pub folder: PathBuf,
    /// Where this machine writes down what sessions left on it.
    pub behind: PathBuf,
}

impl Dest {
    pub(super) fn of(project: &Where) -> io::Result<Dest> {
        let row = projects()
            .into_iter()
            .find(|p| {
                p.agent == project.agent
                    && crate::projects::same_path(&p.path, Path::new(&project.path))
            })
            .ok_or_else(|| io::Error::other("the project is not in the list there any more"))?;
        let registry = Registry::load();
        let account = match (&registry, row.pinned) {
            (Some(registry), false) => registry.resolve(&row.path),
            _ => row.account.clone(),
        };
        let config = registry
            .as_ref()
            .and_then(|r| r.account(&account))
            .map(|a| a.config_dir.clone())
            .or_else(conversations::config_dir)
            .ok_or_else(|| io::Error::other("there is nowhere conversations are kept"))?;
        let folder = PathBuf::from(&row.path);
        if !folder.is_dir() {
            return fail(format!("there is no folder at {}", row.path));
        }
        Ok(Dest {
            home: home_dir().ok_or_else(|| io::Error::other("there is no home directory"))?,
            config,
            folder,
            behind: super::behind_dir(),
        })
    }

    pub fn have(&self, checkouts: &[Checkout]) -> io::Result<Vec<Vec<String>>> {
        checkouts
            .iter()
            .map(|at| repo::tips(&self.folder, at))
            .collect()
    }

    /// Whether this conversation is open here, and whether another is.
    fn open(&self, id: &str) -> (bool, bool) {
        let folder = self.folder.to_string_lossy();
        let found = conversations::list_in(&self.config, &folder, &mut Default::default());
        let live = |f: &conversations::Found| {
            f.pid
                .iter()
                .chain(&f.jobs)
                .any(|p| contain::is_process(p.pid, p.start))
        };
        let this = found.iter().any(|f| f.id == id && live(f));
        (this, found.iter().any(|f| f.id != id && live(f)))
    }

    pub fn take_in(&self, from: impl Read, scratch: &Path) -> io::Result<TakenIn> {
        let items: Vec<(What, PathBuf)> = stream::read(from, scratch)?;
        let Some((What::List, list)) = items.first() else {
            return fail("what arrived is not a session");
        };
        let list: List = serde_json::from_slice(&std::fs::read(list)?).map_err(io::Error::other)?;
        let id = list.conversation.as_str();
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return fail("what arrived is not a session");
        }
        let mut left = list.left;
        let transcript = items
            .iter()
            .find(|(what, _)| matches!(what, What::Transcript))
            .map(|(_, path)| std::fs::read(path))
            .ok_or_else(|| io::Error::other("the conversation itself did not arrive"))??;

        // Look at all of it first.
        let (this, busy) = self.open(id);
        let mut clashes = Vec::new();
        let folder = self.folder.to_string_lossy().into_owned();
        if this {
            clashes.push("the conversation is open there already".to_string());
        } else if !can_receive(&self.config, &folder, id, &transcript)? {
            clashes.push("the conversation is there already, and went on differently".to_string());
        }
        let dir = dir_for(&self.config, &folder);
        let behind = Behind::read(&self.behind, id);
        let mut plans = Vec::new();
        let mut looked = Ok(());
        for (n, sent) in list.sent.iter().enumerate() {
            let bundle = items
                .iter()
                .find(|(what, _)| matches!(what, What::Bundle(of) if *of == n))
                .map(|(_, path)| path.as_path());
            if sent.bundled && bundle.is_none() {
                looked = fail("some of the project's commits did not arrive");
                break;
            }
            let held = behind.checkouts.get(&sent.at.rel);
            match repo::plan(
                &self.folder,
                sent,
                bundle,
                (id, n),
                busy,
                held,
                &mut clashes,
            ) {
                Ok(plan) => plans.push(plan),
                Err(e) => {
                    looked = Err(e);
                    break;
                }
            }
        }
        let mut place = Vec::new();
        let mut beside = Vec::new();
        for (what, from) in &items {
            match what {
                What::File { origin, exec } => {
                    let to = origin.land(&self.folder, &dir.join("memory"), &self.home, id);
                    let Some(to) = to else {
                        left.push(format!("{} — there is no place for it there", origin.path));
                        continue;
                    };
                    // Something there that cannot be read counts as different.
                    let there = to.exists();
                    let same = there && stream::same(from, &to).unwrap_or(false);
                    if there && !same && !behind.is_untouched(&to) {
                        if origin.in_project.is_some() {
                            clashes.push(format!("{} is different there", to.display()));
                        } else {
                            left.push(format!(
                                "{} — a different one is there already",
                                to.display()
                            ));
                        }
                    } else if !same {
                        place.push((from, to, *exec, origin.in_project.is_some()));
                    }
                }
                What::History { kind, rel } if HISTORY.contains(&kind.as_str()) => {
                    beside
                        .extend(joined(&self.config.join(kind).join(id), rel).map(|to| (from, to)));
                }
                What::Beside(rel) => {
                    beside.extend(joined(&dir.join(id), rel).map(|to| (from, to)));
                }
                _ => {}
            }
        }
        if looked.is_err() || !clashes.is_empty() {
            for plan in &plans {
                plan.forget();
            }
            looked?;
            return fail(in_the_way(&clashes));
        }

        // Nothing is in the way. The conversation goes last: until it is there,
        // asking again starts from the beginning.
        let half = |e: io::Error| {
            io::Error::other(format!(
                "it stopped part way ({e}); some of the files are there, the session has not \
                 moved, and it can be asked for again"
            ))
        };
        for plan in &plans {
            plan.apply().map_err(half)?;
        }
        for (from, to, exec, needed) in place {
            match stream::place(from, &to, exec) {
                Err(e) if needed => return Err(half(e)),
                Err(e) => left.push(format!("{} — it could not be written ({e})", to.display())),
                Ok(()) => {}
            }
        }
        for (from, to) in beside {
            stream::place(from, &to, false).map_err(half)?;
        }
        receive(&self.config, &folder, id, &transcript).map_err(half)?;
        behind::back(&self.behind, id);
        for plan in &plans {
            plan.forget();
        }
        Ok(TakenIn {
            left,
            length: transcript.len() as u64,
        })
    }
}

fn in_the_way(clashes: &[String]) -> String {
    let more = match clashes.len().saturating_sub(NAMED) {
        0 => String::new(),
        n => format!("; and {n} more"),
    };
    let named: Vec<&str> = clashes.iter().take(NAMED).map(String::as_str).collect();
    format!(
        "something is in the way, so nothing was changed: {}{more}",
        named.join("; ")
    )
}
