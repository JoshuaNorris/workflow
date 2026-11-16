//! The marks a person puts on a row: waiting and muted on a session, and later,
//! top priority, elsewhere, checkouts per task and muted on a project.
//!
//! Split out of `serve.rs` when that file reached the 500-line limit (Rule 3).
//! The seam is the honest one: each of these flips one flag on one row and is
//! answered only when the row is not there.

use wf_core::proto::Request;

use crate::daemon::Daemon;

/// Put the mark on, or take it off. The error is what the client is told.
pub(super) fn mark(daemon: &Daemon, req: &Request) -> Result<(), String> {
    let (found, missing) = match *req {
        Request::SetWaiting { session, on } => (
            daemon.set_waiting(session, on),
            "that session is no longer there",
        ),
        Request::SetMuted { target, on } => {
            (daemon.set_muted(target, on), "that is no longer there")
        }
        Request::SetLater { project, on } => (daemon.set_later(project, on), NO_PROJECT),
        Request::SetPriority { project, on } => (daemon.set_priority(project, on), NO_PROJECT),
        Request::SetElsewhere { project, on } => {
            let now = wf_core::clock::now_ms();
            (daemon.set_elsewhere(project, on, now), NO_PROJECT)
        }
        Request::SetIsolated { project, on } => (daemon.set_isolated(project, on), NO_PROJECT),
        _ => (true, ""),
    };
    if found {
        Ok(())
    } else {
        Err(missing.to_string())
    }
}

const NO_PROJECT: &str = "that project is no longer in the list";
