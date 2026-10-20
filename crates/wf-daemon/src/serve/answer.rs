//! What a connection sends back for work it handed to another thread.
//!
//! Split out of `serve.rs` when that file reached the 500-line limit (Rule 3).
//! The seam is the honest one: nothing here touches the connection, only what
//! the answer to a finished job says.

use std::io;
use std::sync::Arc;

use wf_core::proto::{EntityId, Event};

use crate::daemon::Daemon;

/// Register a folder, and say so when there was nothing to do.
///
/// The daemon's own `add_project` is idempotent — a daemon restarted in a
/// directory it already knows must find its project rather than grow a second
/// one. A person pressing "add a project" on one that is already there has
/// asked a different question, and deserves the answer to it.
pub(super) fn add_project(daemon: &Arc<Daemon>, path: &str) -> io::Result<EntityId> {
    let path = std::path::Path::new(path);
    if daemon.project_at(path).is_some() {
        return Err(io::Error::other(format!(
            "{} is already in the list",
            path.display()
        )));
    }
    daemon.add_project(path)
}

/// What to send back for a job that ran somewhere else: what it made, or why
/// it did not.
pub(super) fn answer<T>(
    outcome: Result<io::Result<T>, tokio::task::JoinError>,
    made: impl FnOnce(T) -> Event,
) -> Event {
    match trouble(outcome) {
        Ok(value) => made(value),
        Err(message) => Event::Error { message },
    }
}

/// The same, for a job with nothing to hand back. A panic is reported as an
/// error rather than swallowed: the client asked for something and is owed an
/// answer either way.
pub(super) fn trouble<T>(
    outcome: Result<io::Result<T>, tokio::task::JoinError>,
) -> Result<T, String> {
    match outcome {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err("that did not finish".to_string()),
    }
}
