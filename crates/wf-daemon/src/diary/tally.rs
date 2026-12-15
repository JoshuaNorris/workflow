//! From what happened to how long things were live: the arithmetic of the
//! record of working time, with no clock, no file and no daemon.
//!
//! The record keeps **facts** — this session started working, this one
//! stopped and is waiting, somebody typed into that one, the daemon was still
//! here a minute later — and never a total. Totals are worked out here, every
//! time they are asked for, which is what lets the rules below change and the
//! whole history be read again under the new ones.
//!
//! A project is live while:
//!
//! * one of its sessions is working;
//! * one of them has been waiting on its person for less than the grace —
//!   five minutes, or fifteen for a project marked top priority;
//! * somebody typed into one of them less than the grace ago;
//! * somebody stayed on one for [`Rules::dwell`] or longer, less than the
//!   grace ago — the pane follows the cursor, so a row the cursor only went
//!   past was never looked at;
//! * somebody said they were working on it in another app.
//!
//! **A minute has one label.** While a project is marked as in another app,
//! that is what its minutes are, and its sessions are not credited for them as
//! well: their stretches are cut where the mark begins and pick up where it
//! ends, so a day's spans add up to the project's time.
//!
//! **And only while the daemon was there to see it.** It writes a heartbeat
//! once a minute while anything is live, and a gap between two facts longer
//! than [`Rules::gap`] is a machine that slept, or a daemon that was not
//! running: nothing is counted across one, whatever was open on either side.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use wf_core::proto::Span;

/// What a fact says happened.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A daemon started. Every session the last one held has gone.
    Start,
    /// The daemon is still here, and something is live.
    Beat,
    /// A session started working.
    Busy,
    /// A session stopped working and is waiting on its person, or finished.
    Wait,
    /// A session ended, or its row went.
    Off,
    /// Somebody typed into a session. Before 2026-11-02 this also meant the
    /// pane landed on it, which is why those days read high.
    Typed,
    /// The pane landed on a session.
    Looked,
    /// And moved off it, or the client went.
    Left,
    /// Somebody said they are working on a project in another app.
    Away,
    /// And stopped saying so.
    Back,
}

/// What a fact is about, as it stood at the moment: kept by name and folder
/// rather than by id, so the time outlives the row.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Who {
    pub path: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ticket: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub priority: bool,
    /// The agent the project talks to, or empty for an ordinary project.
    /// Several agents can share a folder, so the folder alone is not the
    /// project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
}

/// Which project a fact is about, for telling one project's time from
/// another's: its folder, and the agent it talks to there.
pub type Project = (String, String);

impl Who {
    pub fn project(&self) -> Project {
        (self.path.clone(), self.agent.clone())
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// One line of the record.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Fact {
    /// When, in milliseconds since the epoch.
    pub t: u64,
    pub k: Kind,
    /// The session, by its row's id — never reused, restarts included. Zero
    /// for a fact about a project or about the daemon.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub s: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<Who>,
}

impl Fact {
    pub fn new(t: u64, k: Kind, s: u64, who: Option<Who>) -> Fact {
        Fact { t, k, s, who }
    }
}

/// The four numbers the arithmetic turns on, in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// How long a session may wait on its person, or go untouched after
    /// being typed into, and still count.
    pub grace: u64,
    /// The same, for a project marked top priority: the one most likely to
    /// have sent its person off to another app for a while.
    pub priority_grace: u64,
    /// The longest silence between two facts that is still the daemon
    /// watching. Two and a half heartbeats, so one late beat is not a sleep.
    pub gap: u64,
    /// How long the pane must stay on a session for that to be looking at it
    /// rather than going past it.
    pub dwell: u64,
}

/// The rules Josh asked for (2026-10-28; `dwell`, 2026-11-02).
pub const RULES: Rules = Rules {
    grace: 5 * 60_000,
    priority_grace: 15 * 60_000,
    gap: 150_000,
    dwell: 30_000,
};

impl Rules {
    fn grace(&self, who: &Who) -> u64 {
        if who.priority {
            self.priority_grace
        } else {
            self.grace
        }
    }
}

/// What a span is counted under: a project (its folder and agent), the ticket,
/// and whether the work was in another app.
type Key = (Project, String, bool);

/// One stretch of something being live, before it is cut to what the daemon
/// actually saw.
struct Raw {
    start: u64,
    end: u64,
    who: Who,
    away: bool,
}

/// The spans live between `from` and `to`, given everything that happened —
/// including a little before `from`, for what was already going then. All
/// three times in milliseconds; `now` is where anything still going stops.
///
/// One span per project, ticket and kind of work, per unbroken stretch, so
/// two sessions working in one project at once count once for it.
pub fn tally(facts: &[Fact], from: u64, to: u64, now: u64, rules: &Rules) -> Vec<Span> {
    let end = to.min(now);
    if end <= from {
        return Vec::new();
    }
    let mut facts: Vec<&Fact> = facts.iter().filter(|f| f.t < end).collect();
    facts.sort_by_key(|f| f.t);

    let seen = coverage(&facts, now, rules.gap);
    let mut groups: HashMap<Key, (Who, Vec<(u64, u64)>)> = HashMap::new();
    for raw in raw(&facts, end, rules) {
        let start = raw.start.max(from);
        let stop = raw.end.min(end);
        if stop <= start {
            continue;
        }
        let key = (raw.who.project(), raw.who.ticket.clone(), raw.away);
        let group = groups
            .entry(key)
            .or_insert_with(|| (raw.who.clone(), Vec::new()));
        // The latest name wins, for a project renamed or moved part way.
        group.0 = raw.who;
        for (a, b) in &seen {
            let (a, b) = (start.max(*a), stop.min(*b));
            if a < b {
                group.1.push((a, b));
            }
        }
    }

    // Each project's time in another app, whatever the ticket, which its
    // sessions' own stretches give way to.
    let mut elsewhere: HashMap<Project, Vec<(u64, u64)>> = HashMap::new();
    for ((project, _, away), (_, stretches)) in &groups {
        if *away {
            elsewhere
                .entry(project.clone())
                .or_default()
                .extend(stretches.iter().copied());
        }
    }
    let elsewhere: HashMap<Project, Vec<(u64, u64)>> = elsewhere
        .into_iter()
        .map(|(project, s)| (project, union(s)))
        .collect();

    let mut spans = Vec::new();
    for ((project, _, away), (who, stretches)) in groups {
        let mut stretches = union(stretches);
        if !away {
            if let Some(cuts) = elsewhere.get(&project) {
                stretches = minus(&stretches, cuts);
            }
        }
        for (a, b) in stretches {
            let (start, end) = (a / 1000, b / 1000);
            if end > start {
                spans.push(Span {
                    start,
                    end,
                    project: who.name.clone(),
                    path: who.path.clone(),
                    account: who.account.clone(),
                    ticket: who.ticket.clone(),
                    away,
                    agent: who.agent.clone(),
                });
            }
        }
    }
    spans.sort_by(|a, b| (a.start, &a.path, &a.agent).cmp(&(b.start, &b.path, &b.agent)));
    spans
}

/// Whether anything is live at `now`, by the rules, as if the daemon had
/// been watching the whole time. What decides whether a heartbeat is worth
/// writing: a beat is the evidence, so it cannot also be the question.
pub fn live_at(facts: &[Fact], now: u64, rules: &Rules) -> bool {
    let unbroken = Rules {
        gap: u64::MAX,
        ..*rules
    };
    let mut facts: Vec<&Fact> = facts.iter().filter(|f| f.t <= now).collect();
    facts.sort_by_key(|f| f.t);
    raw(&facts, now + 1, &unbroken)
        .iter()
        .any(|r| r.start <= now && r.end > now)
}

/// The stretches the daemon was watching: wherever two facts in a row are
/// close enough together, and from the last fact to `now` if that is.
fn coverage(facts: &[&Fact], now: u64, gap: u64) -> Vec<(u64, u64)> {
    let mut seen = Vec::new();
    for pair in facts.windows(2) {
        let (a, b) = (pair[0].t, pair[1].t);
        if b - a <= gap {
            seen.push((a, b));
        }
    }
    if let Some(last) = facts.last() {
        if now >= last.t && now - last.t <= gap {
            seen.push((last.t, now));
        }
    }
    union(seen)
}

/// Every stretch something was live, from the facts alone.
fn raw(facts: &[&Fact], end: u64, rules: &Rules) -> Vec<Raw> {
    let mut out = Vec::new();
    let mut busy: HashMap<u64, (u64, Who)> = HashMap::new();
    let mut away: HashMap<Project, (u64, Who)> = HashMap::new();
    let mut looks: HashMap<u64, (u64, Who)> = HashMap::new();
    let close = |out: &mut Vec<Raw>, (start, who): (u64, Who), end: u64, away: bool| {
        out.push(Raw {
            start,
            end,
            who,
            away,
        });
    };
    // A look ending: the grace from when it began, if it lasted.
    let looked = |out: &mut Vec<Raw>, (start, who): (u64, Who), until: u64| {
        if until.saturating_sub(start) >= rules.dwell {
            let end = start + rules.grace(&who);
            out.push(Raw {
                start,
                end,
                who,
                away: false,
            });
        }
    };
    for f in facts {
        match (f.k, &f.who) {
            (Kind::Start, _) => {
                for (_, open) in busy.drain() {
                    close(&mut out, open, f.t, false);
                }
                for (_, open) in away.drain() {
                    close(&mut out, open, f.t, true);
                }
                for (_, open) in looks.drain() {
                    looked(&mut out, open, f.t);
                }
            }
            (Kind::Busy, Some(who)) => {
                busy.entry(f.s).or_insert((f.t, who.clone()));
            }
            (Kind::Wait | Kind::Off, who) => {
                if let Some(open) = busy.remove(&f.s) {
                    close(&mut out, open, f.t, false);
                }
                if let (Kind::Wait, Some(who)) = (f.k, who) {
                    let end = f.t + rules.grace(who);
                    close(&mut out, (f.t, who.clone()), end, false);
                }
            }
            (Kind::Typed, Some(who)) => {
                let end = f.t + rules.grace(who);
                close(&mut out, (f.t, who.clone()), end, false);
            }
            (Kind::Looked, Some(who)) => {
                looks.entry(f.s).or_insert((f.t, who.clone()));
            }
            (Kind::Left, _) => {
                if let Some(open) = looks.remove(&f.s) {
                    looked(&mut out, open, f.t);
                }
            }
            (Kind::Away, Some(who)) => {
                away.entry(who.project()).or_insert((f.t, who.clone()));
            }
            (Kind::Back, Some(who)) => {
                if let Some(open) = away.remove(&who.project()) {
                    close(&mut out, open, f.t, true);
                }
            }
            _ => {}
        }
    }
    for (_, open) in busy {
        close(&mut out, open, end, false);
    }
    for (_, open) in away {
        close(&mut out, open, end, true);
    }
    for (_, open) in looks {
        looked(&mut out, open, end);
    }
    out
}

/// Overlapping or touching stretches as one.
pub(super) fn union(mut stretches: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    stretches.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (a, b) in stretches {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// `stretches` with every part `cuts` covers taken out. Both already one
/// stretch per unbroken run, in order, as [`union`] leaves them.
pub(super) fn minus(stretches: &[(u64, u64)], cuts: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for &(mut a, b) in stretches {
        for &(x, y) in cuts {
            if y <= a || x >= b {
                continue;
            }
            if x > a {
                out.push((a, x));
            }
            a = a.max(y);
            if a >= b {
                break;
            }
        }
        if a < b {
            out.push((a, b));
        }
    }
    out
}

/// The ticket a branch is named after: two to ten letters, a dash and a
/// number, at the start of a word — `TT-671` out of `tt-671-export-fix` or
/// `feature/MER-421`. Empty for a branch that names none.
pub fn ticket(branch: &str) -> String {
    let chars: Vec<char> = branch.chars().collect();
    for start in 0..chars.len() {
        if start > 0 && chars[start - 1].is_ascii_alphanumeric() {
            continue;
        }
        let letters = chars[start..]
            .iter()
            .take_while(|c| c.is_ascii_alphabetic())
            .count();
        if !(2..=10).contains(&letters) || chars.get(start + letters) != Some(&'-') {
            continue;
        }
        let digits = chars[start + letters + 1..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count();
        if digits == 0 {
            continue;
        }
        let end = start + letters + 1 + digits;
        return chars[start..end].iter().collect::<String>().to_uppercase();
    }
    String::new()
}

#[cfg(test)]
mod tests;
