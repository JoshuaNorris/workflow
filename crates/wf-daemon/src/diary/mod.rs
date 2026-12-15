//! The record of working time (M2.9): when each project was live, kept as a
//! file of facts the next daemon reads back.
//!
//! **Facts, not totals.** Every line says something that happened — a session
//! started working, stopped, was typed into; somebody said they were working
//! in another app; the daemon was still here — and how long anything lasted is
//! worked out from them when asked ([`tally`]). The rules that turn the one
//! into the other can then change, and every past day is read again under the
//! new ones.
//!
//! **Copied, not looked up.** Each fact carries the project's name, folder,
//! account and ticket as they were at that moment, so moving a project,
//! putting it away or changing its account later rewrites nothing.
//!
//! One file a month, `time/2026-10.jsonl` under the instance directory, a
//! line per fact, only ever appended to. The last few days are also held in
//! memory, which is what "today" and "this week" are answered from.
//!
//! A diary with no directory — a test's daemon, and every daemon until the
//! binary says where — records nothing and answers every question with
//! nothing, the same way the store's `Nowhere` keeps nothing.

pub mod far;
pub mod idle;
pub mod merge;
pub mod tally;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use wf_core::clock::{self, DAY};
use wf_core::proto::TimeReport;

pub use tally::{Fact, Kind, Who, RULES};

/// How much of the record is kept in memory: a week, and the days either side
/// of one that a question about it can reach into.
const KEEP: u64 = 9 * DAY * 1000;

/// How far before a stretch asked about the facts are read, for what was
/// already going when it began: a session working since the evening before.
const LOOKBACK: u64 = DAY * 1000;

/// The shortest gap between two "somebody typed" facts for one session.
/// Each one keeps the session live for minutes, so one per half minute says
/// all there is to say — and a person typing is several hundred a minute.
const TYPED_EVERY: u64 = 30_000;

pub struct Diary {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Where the files go. `None` records nothing.
    dir: Option<PathBuf>,
    /// The month being written, and the file it is written to.
    open: Option<(String, File)>,
    /// The last [`KEEP`] of the record.
    recent: Vec<Fact>,
    /// When each session was last said to be typed into.
    typed: HashMap<u64, u64>,
    /// When the clock last came round. A gap much longer than a minute since
    /// is a machine that slept.
    ticked: u64,
}

impl Default for Diary {
    fn default() -> Diary {
        Diary {
            inner: Mutex::new(Inner::default()),
        }
    }
}

impl Diary {
    /// Start keeping the record in `dir`, picking up what is already there.
    /// Says so with a `Start`: whatever the last daemon held is over.
    pub fn keep_in(&self, dir: &Path) {
        if self.mirror_in(dir) {
            self.write(Fact::new(clock::now_ms(), Kind::Start, 0, None));
        }
    }

    /// Keep a record in `dir` that this daemon does not make: another
    /// machine's, copied here ([`far`]). The same as [`Diary::keep_in`] but
    /// with no `Start`, because no daemon started here. False when the
    /// directory cannot be used.
    pub fn mirror_in(&self, dir: &Path) -> bool {
        if let Err(e) = wf_core::dirs::private_dir(dir) {
            crate::log(format_args!(
                "no record of working time: cannot use {}: {e}",
                dir.display()
            ));
            return false;
        }
        let now = clock::now_ms();
        let recent = read(dir, now.saturating_sub(KEEP), now);
        let mut inner = self.inner.lock().expect("diary lock");
        inner.dir = Some(dir.to_path_buf());
        inner.recent = recent;
        inner.ticked = now;
        true
    }

    /// Whether this diary is keeping a record at all.
    pub fn is_kept(&self) -> bool {
        self.inner.lock().expect("diary lock").dir.is_some()
    }

    /// Something happened. Written to the file at once and kept in memory.
    pub fn write(&self, fact: Fact) {
        let mut inner = self.inner.lock().expect("diary lock");
        let Some(dir) = inner.dir.clone() else {
            return;
        };
        let month = month_of(fact.t);
        if inner.open.as_ref().is_none_or(|(m, _)| *m != month) {
            inner.open = open(&dir, &month);
        }
        if let Some((_, file)) = inner.open.as_mut() {
            if let Ok(mut line) = serde_json::to_string(&fact) {
                line.push('\n');
                // A line that will not go is a minute of the record lost, and
                // nothing anyone is waiting on: said once in the log, and the
                // next fact tries again on a fresh handle.
                if let Err(e) = file.write_all(line.as_bytes()) {
                    crate::log(format_args!("could not add to the time record: {e}"));
                    inner.open = None;
                }
            }
        }
        let floor = fact.t.saturating_sub(KEEP);
        inner.recent.retain(|f| f.t >= floor);
        inner.recent.push(fact);
    }

    /// Somebody typed into a session, or opened it. At most one fact per
    /// session per [`TYPED_EVERY`].
    pub fn typed(&self, session: u64, who: Who) {
        let now = clock::now_ms();
        {
            let mut inner = self.inner.lock().expect("diary lock");
            if inner.dir.is_none() {
                return;
            }
            let last = inner.typed.get(&session).copied().unwrap_or(0);
            if now.saturating_sub(last) < TYPED_EVERY {
                return;
            }
            inner.typed.insert(session, now);
        }
        self.write(Fact::new(now, Kind::Typed, session, Some(who)));
    }

    /// The clock came round: a heartbeat if anything is live, so the time
    /// since the last one is known to have been watched. Returns when it last
    /// came round, which is how a caller tells a minute from a sleep.
    pub fn tick(&self) -> u64 {
        let now = clock::now_ms();
        let (live, before) = {
            let mut inner = self.inner.lock().expect("diary lock");
            if inner.dir.is_none() {
                return now;
            }
            let before = std::mem::replace(&mut inner.ticked, now);
            (tally::live_at(&inner.recent, now, &RULES), before)
        };
        if live {
            self.write(Fact::new(now, Kind::Beat, 0, None));
        }
        before
    }

    /// The projects marked as being worked on in another app, as the record
    /// has them: the last `Away` for each folder with no `Back` after it.
    pub fn away(&self) -> Vec<Who> {
        let inner = self.inner.lock().expect("diary lock");
        let mut open: Vec<Who> = Vec::new();
        for f in &inner.recent {
            match (f.k, &f.who) {
                (Kind::Away, Some(who)) if !open.iter().any(|w| w.project() == who.project()) => {
                    open.push(who.clone());
                }
                (Kind::Back, Some(who)) => open.retain(|w| w.project() != who.project()),
                (Kind::Start, _) => open.clear(),
                _ => {}
            }
        }
        open
    }

    /// What was live between `from` and `to`, in seconds since the epoch.
    /// From memory when it reaches back no further than that does, and from
    /// the files otherwise.
    pub fn report(&self, from: u64, to: u64) -> TimeReport {
        let now = clock::now_ms();
        let (from_ms, to_ms) = (from * 1000, to.saturating_mul(1000));
        let floor = from_ms.saturating_sub(LOOKBACK);
        let facts = {
            let inner = self.inner.lock().expect("diary lock");
            let Some(dir) = inner.dir.clone() else {
                return TimeReport {
                    from,
                    to,
                    now: now / 1000,
                    spans: Vec::new(),
                };
            };
            if floor >= now.saturating_sub(KEEP) {
                inner.recent.clone()
            } else {
                drop(inner);
                read(&dir, floor, to_ms.min(now))
            }
        };
        TimeReport {
            from,
            to,
            now: now / 1000,
            spans: tally::tally(&facts, from_ms, to_ms, now, &RULES),
        }
    }

    /// Everything held in memory. For a test that wants to see what was said.
    #[cfg(test)]
    pub(crate) fn recent(&self) -> Vec<Fact> {
        self.inner.lock().expect("diary lock").recent.clone()
    }

    /// Today so far, from local midnight.
    pub fn today(&self) -> TimeReport {
        let now = clock::now();
        self.report(clock::midnight(now), now + 1)
    }
}

/// `2026-10`, for the month holding `t` (milliseconds) in UTC. The file a fact
/// goes in, which is nobody's business but this module's.
fn month_of(t: u64) -> String {
    let (y, m, _) = clock::civil((t / 1000 / DAY) as i64);
    format!("{y:04}-{m:02}")
}

/// The month's file, for appending.
fn open(dir: &Path, month: &str) -> Option<(String, File)> {
    let path = dir.join(format!("{month}.jsonl"));
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        Ok(file) => Some((month.to_string(), file)),
        Err(e) => {
            crate::log(format_args!(
                "cannot write the time record at {}: {e}",
                path.display()
            ));
            None
        }
    }
}

/// Every fact from `from` to `to` (milliseconds), out of whichever monthly
/// files cover them. A line that does not read is skipped: a file cut short
/// by a crash loses that line, not the month.
fn read(dir: &Path, from: u64, to: u64) -> Vec<Fact> {
    let mut months = Vec::new();
    let mut day = from / 1000 / DAY;
    while day <= to / 1000 / DAY {
        let month = month_of(day * DAY * 1000);
        if months.last() != Some(&month) {
            months.push(month);
        }
        day += 1;
    }
    let mut facts = Vec::new();
    for month in months {
        let Ok(file) = File::open(dir.join(format!("{month}.jsonl"))) else {
            continue;
        };
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if let Ok(fact) = serde_json::from_str::<Fact>(&line) {
                if fact.t >= from && fact.t <= to {
                    facts.push(fact);
                }
            }
        }
    }
    facts.sort_by_key(|f| f.t);
    facts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn somewhere(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-diary-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn who() -> Who {
        Who {
            path: "C:/code/app".into(),
            name: "app".into(),
            ..Who::default()
        }
    }

    #[test]
    fn a_diary_with_nowhere_to_write_records_nothing() {
        let diary = Diary::default();
        diary.write(Fact::new(clock::now_ms(), Kind::Busy, 1, Some(who())));
        assert!(!diary.is_kept());
        assert!(diary.today().spans.is_empty());
    }

    #[test]
    fn what_was_written_is_read_back_by_the_next_daemon() {
        let dir = somewhere("reread");
        let first = Diary::default();
        first.keep_in(&dir);
        let then = clock::now_ms() - 5 * 60_000;
        first.write(Fact::new(then, Kind::Away, 0, Some(who())));
        drop(first);

        let second = Diary::default();
        second.keep_in(&dir);
        let facts = &second.inner.lock().unwrap().recent;
        assert!(facts.iter().any(|f| f.k == Kind::Away && f.t == then));
        assert_eq!(
            facts.iter().filter(|f| f.k == Kind::Start).count(),
            2,
            "each daemon says it started"
        );
    }

    #[test]
    fn typing_is_written_once_per_half_minute() {
        let dir = somewhere("typed");
        let diary = Diary::default();
        diary.keep_in(&dir);
        for _ in 0..50 {
            diary.typed(7, who());
        }
        let inner = diary.inner.lock().unwrap();
        assert_eq!(
            inner.recent.iter().filter(|f| f.k == Kind::Typed).count(),
            1
        );
    }

    #[test]
    fn a_mark_with_no_end_is_still_open_and_a_restart_closes_it() {
        let dir = somewhere("away");
        let diary = Diary::default();
        diary.keep_in(&dir);
        diary.write(Fact::new(clock::now_ms(), Kind::Away, 0, Some(who())));
        assert_eq!(diary.away(), [who()]);
        diary.keep_in(&dir);
        assert!(diary.away().is_empty());
    }
}
