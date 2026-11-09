//! The record of working time, as the wire carries it. Split out of
//! `proto.rs` when that file reached the 500-line limit (Rule 3).

use serde::{Deserialize, Serialize};

/// A stretch of time a project was live, as the record of working time keeps
/// it: one project, one ticket, and whether the work was in another app.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Span {
    /// Seconds since the epoch.
    pub start: u64,
    pub end: u64,
    /// The project's name and folder as they were at the time, so a project
    /// moved or forgotten since keeps the time it had.
    pub project: String,
    pub path: String,
    /// The account it ran as, or empty where nothing said.
    pub account: String,
    /// The ticket its branch was named after (`TT-671`), or empty.
    pub ticket: String,
    /// True for time somebody said they were spending in another app.
    pub away: bool,
    /// The agent the project talks to, or empty for an ordinary one. With
    /// `path`, what tells one project's time from another's: several agents
    /// can share a folder. A default on the wire for the same reason as the
    /// project's own.
    #[serde(default)]
    pub agent: String,
}

/// What the record of working time says about a stretch of days: every span
/// that falls inside it, cut to fit, earliest first.
#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct TimeReport {
    /// The stretch asked about, in seconds since the epoch.
    pub from: u64,
    pub to: u64,
    /// When the daemon answered. A span still going ends here.
    pub now: u64,
    pub spans: Vec<Span>,
}
