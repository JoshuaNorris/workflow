//! Other machines' records of working time, kept on this one (M3.28).
//!
//! Every machine's daemon keeps its own record, of the sessions it runs
//! ([`super`]). This machine's daemon also keeps a **copy of each box's**, so
//! that its own answers — today's line, the hours panel — count time spent on
//! a box exactly as they count time spent here. The copy is fetched by
//! [`crate::boxes`]; this module is what it is fetched as, and where it goes.
//!
//! **A box hands over its record with a command, not a message.**
//! `wf-daemon record <since>` reads the box's own files and prints them
//! ([`export`]), so asking costs one ssh call and the box's daemon — and the
//! sessions it holds — are never touched or restarted for it.
//!
//! **Each box's copy is a record of its own**, `time/hosts/<name>/` beside
//! this machine's months, and it is tallied on its own: a box's heartbeats say
//! when the box was watching, and must not stand in for this machine's, nor
//! a box restarting end this machine's sessions. Only the spans are put
//! together, by [`super::merge`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use wf_core::proto::Span;

use super::{month_of, Diary, Fact};
use crate::store::{Json, Store};

/// The most facts one `record` hands over. The rest come on the next ask,
/// from where this one stopped.
pub const LIMIT: usize = 20_000;

/// A box's project, as much of it as telling which of this machine's projects
/// it is a copy of needs.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct FarProject {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub home: String,
}

/// What a box said, the first line of what `record` prints.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct Header {
    pub projects: Vec<FarProject>,
}

/// What `wf-daemon record <since>` prints on a box: a [`Header`] line naming
/// its projects as they are saved, then every fact of its record from `since`
/// (milliseconds) on, oldest first, at most [`LIMIT`] of them.
pub fn export(time_dir: &Path, state_file: &Path, since: u64) -> String {
    let projects = Json::at(state_file)
        .load()
        .projects
        .into_iter()
        .map(|p| FarProject {
            name: p.name,
            path: p.path,
            agent: p.agent,
            home: p.home,
        })
        .collect();
    let mut out = serde_json::to_string(&Header { projects }).unwrap_or_default();
    out.push('\n');
    for fact in read_since(time_dir, since).into_iter().take(LIMIT) {
        if let Ok(line) = serde_json::to_string(&fact) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

/// What `record` printed, read back: the header and the facts. `None` when
/// the first line is not a header, which is what an older box says — nothing
/// usable.
pub fn parse(text: &str) -> Option<(Header, Vec<Fact>)> {
    let mut lines = text.lines();
    let header: Header = serde_json::from_str(lines.next()?.trim_start_matches('\u{feff}')).ok()?;
    let facts = lines
        .filter_map(|l| serde_json::from_str::<Fact>(l.trim()).ok())
        .collect();
    Some((header, facts))
}

/// Every fact in `dir` from `since` on, oldest first, out of the months that
/// can hold them.
fn read_since(dir: &Path, since: u64) -> Vec<Fact> {
    let first = month_of(since);
    let mut months: Vec<String> = month_files(dir)
        .into_iter()
        .filter(|m| *m >= first)
        .collect();
    months.sort();
    let mut facts: Vec<Fact> = months
        .iter()
        .flat_map(|m| read_month(&dir.join(format!("{m}.jsonl"))))
        .filter(|f| f.t >= since)
        .collect();
    facts.sort_by_key(|f| f.t);
    facts
}

/// One month's file, every line that reads. Opened the way `Get-Content`
/// would, so a box's own daemon holding it open for appending is no obstacle.
fn read_month(path: &Path) -> Vec<Fact> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Fact>(l).ok())
        .collect()
}

/// The months a record directory has files for, as `2026-10`.
fn month_files(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let month = name.strip_suffix(".jsonl")?;
            (month.len() == 7 && month.as_bytes()[4] == b'-').then(|| month.to_string())
        })
        .collect()
}

/// One box's copy: its record, the projects it last named, and how far the
/// copy reaches.
struct Mirror {
    diary: Diary,
    projects: Vec<FarProject>,
    dir: PathBuf,
    /// The time of the newest fact held, and every fact held at that time: the
    /// next ask starts there, and these are not taken twice.
    last: u64,
    at_last: Vec<Fact>,
}

impl Mirror {
    fn open(dir: &Path) -> Mirror {
        let diary = Diary::default();
        diary.mirror_in(dir);
        let projects = std::fs::read_to_string(dir.join("projects.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let mut months = month_files(dir);
        months.sort();
        let newest: Vec<Fact> = months
            .last()
            .map(|m| read_month(&dir.join(format!("{m}.jsonl"))))
            .unwrap_or_default();
        let last = newest.iter().map(|f| f.t).max().unwrap_or(0);
        let at_last = newest.into_iter().filter(|f| f.t == last).collect();
        Mirror {
            diary,
            projects,
            dir: dir.to_path_buf(),
            last,
            at_last,
        }
    }
}

/// Every box's copy, by the box's name.
#[derive(Default)]
pub struct Boxes {
    inner: Mutex<Option<(PathBuf, BTreeMap<String, Mirror>)>>,
    /// Where the links between copies are read from: the app's file, or a
    /// test's own.
    links: Mutex<Option<PathBuf>>,
}

impl Boxes {
    /// Keep the copies under `dir` (`time/hosts`), picking up those already
    /// there — including a box no longer in the hosts file, whose time still
    /// happened.
    pub fn keep_in(&self, dir: &Path, links: &Path) {
        *self.links.lock().expect("links lock") = Some(links.to_path_buf());
        let mut mirrors = BTreeMap::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.filter_map(Result::ok) {
                if e.path().is_dir() {
                    let name = e.file_name().to_string_lossy().to_string();
                    mirrors.insert(name, Mirror::open(&e.path()));
                }
            }
        }
        *self.inner.lock().expect("boxes lock") = Some((dir.to_path_buf(), mirrors));
    }

    /// The links between copies as they stand: read each time, because the
    /// app rewrites the file whenever somebody changes one.
    pub fn links(&self) -> wf_core::links::Links {
        match self.links.lock().expect("links lock").as_deref() {
            Some(path) => wf_core::links::load(path),
            None => wf_core::links::Links::default(),
        }
    }

    /// Whether any box's copy is kept at all.
    pub fn any(&self) -> bool {
        self.inner
            .lock()
            .expect("boxes lock")
            .as_ref()
            .is_some_and(|(_, m)| !m.is_empty())
    }

    /// Where the next ask of `name` starts, in milliseconds. `None` when no
    /// copies are kept at all.
    pub fn since(&self, name: &str) -> Option<u64> {
        let inner = self.inner.lock().expect("boxes lock");
        let (_, mirrors) = inner.as_ref()?;
        Some(mirrors.get(name).map_or(0, |m| m.last))
    }

    /// Take what `name` said: its projects, and the facts newer than the copy.
    /// Returns how many facts were new.
    pub fn take(&self, name: &str, header: Header, facts: Vec<Fact>) -> usize {
        let mut inner = self.inner.lock().expect("boxes lock");
        let Some((root, mirrors)) = inner.as_mut() else {
            return 0;
        };
        let mirror = mirrors
            .entry(name.to_string())
            .or_insert_with(|| Mirror::open(&root.join(name)));
        if mirror.projects != header.projects {
            if let Ok(text) = serde_json::to_string_pretty(&header.projects) {
                let tmp = mirror.dir.join("projects.json.tmp");
                if std::fs::write(&tmp, text).is_ok() {
                    let _ = std::fs::rename(&tmp, mirror.dir.join("projects.json"));
                }
            }
            mirror.projects = header.projects;
        }
        let mut new = 0;
        for fact in facts {
            if fact.t < mirror.last || (fact.t == mirror.last && mirror.at_last.contains(&fact)) {
                continue;
            }
            if fact.t > mirror.last {
                mirror.last = fact.t;
                mirror.at_last.clear();
            }
            mirror.at_last.push(fact.clone());
            mirror.diary.write(fact);
            new += 1;
        }
        new
    }

    /// Each box's spans between `from` and `to` (seconds), tallied from its
    /// own copy alone, with the projects it last named.
    pub fn spans(&self, from: u64, to: u64) -> Vec<(String, Vec<FarProject>, Vec<Span>)> {
        let inner = self.inner.lock().expect("boxes lock");
        let Some((_, mirrors)) = inner.as_ref() else {
            return Vec::new();
        };
        mirrors
            .iter()
            .map(|(name, m)| {
                (
                    name.clone(),
                    m.projects.clone(),
                    m.diary.report(from, to).spans,
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Kind, Who};
    use super::*;

    fn somewhere(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-far-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn who() -> Who {
        Who {
            path: "C:/Mendix/WebCoQuote".into(),
            name: "WebCoQuote".into(),
            account: "titan".into(),
            ..Who::default()
        }
    }

    #[test]
    fn a_box_s_record_is_handed_over_from_where_the_copy_stopped_and_never_twice() {
        let there = somewhere("there");
        let box_diary = Diary::default();
        box_diary.mirror_in(&there);
        let t = wf_core::clock::now_ms() - 10 * 60_000;
        box_diary.write(Fact::new(t, Kind::Busy, 4, Some(who())));
        box_diary.write(Fact::new(t, Kind::Typed, 4, Some(who())));

        let here = somewhere("here");
        let boxes = Boxes::default();
        boxes.keep_in(&here, &here.join("links.json"));
        let state = there.join("no-state.json");
        let (header, facts) = parse(&export(&there, &state, 0)).expect("a header");
        assert_eq!(boxes.take("studio-box", header, facts), 2);

        box_diary.write(Fact::new(t + 60_000, Kind::Wait, 4, Some(who())));
        let since = boxes.since("studio-box").unwrap();
        assert_eq!(since, t);
        let (header, facts) = parse(&export(&there, &state, since)).unwrap();
        assert_eq!(facts.len(), 3, "the facts at `since` come again");
        assert_eq!(
            boxes.take("studio-box", header, facts),
            1,
            "and are not kept twice"
        );

        // A daemon started later picks the copy up where it was.
        let again = Boxes::default();
        again.keep_in(&here, &here.join("links.json"));
        assert_eq!(again.since("studio-box"), Some(t + 60_000));
        let spans = again.spans(t / 1000 - 60, t / 1000 + 3600);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].2[0].account, "titan");
    }

    #[test]
    fn what_an_older_box_says_is_not_a_record() {
        assert!(parse("wf-daemon: unknown command").is_none());
        assert!(parse("").is_none());
    }
}
