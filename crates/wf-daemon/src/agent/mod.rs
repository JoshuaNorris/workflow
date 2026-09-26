//! Supervised sessions: starting one, hearing from it, talking to it, and
//! putting its worktree away.
//!
//! The daemon owns the sessions, so this is where Layer 4 is *used* rather than
//! where it lives — everything with an opinion about Claude Code is in
//! `wf-agent`, and the word "claude" appears in this crate exactly nowhere.
//!
//! The one shape worth knowing: **an agent's id is its row's id**. The hook URL
//! it is launched with carries that number, so a report coming back needs no
//! correlation, no session-id discovery, and no guessing which session a
//! payload belongs to. That is what minting the session id ourselves buys.
//!
//! Three files, and the cut is where the question changes. [`launch`] is
//! starting one and everything that has to be true before its child exists.
//! [`reporting`] is hearing from one: hooks, the progress signal, the timer,
//! and the status machine they all move. [`tending`] is what is done *to* one
//! afterwards — talking to it, retiring it, and putting its worktree away.
//!
//! What stays here is what all three need: the record itself.

use std::path::PathBuf;

use wf_agent::harness::Harness;
use wf_agent::status::Machine;

mod launch;
mod reporting;
mod tending;

pub use launch::name_for;
pub use reporting::SILENCE;
pub use tending::{sanitize, ENTER_DELAY};

/// What the daemon keeps about a supervised session.
pub struct Agent {
    /// What it is doing, as far as anyone can tell.
    pub machine: Machine,
    /// The settings file it was launched with, ours to delete.
    pub settings: Option<PathBuf>,
    /// The session id we minted for it — what a resume uses.
    pub uuid: String,
    /// The harness it was launched with, so picking it up again asks the same
    /// program rather than the built-in one.
    pub harness: Harness,
}
