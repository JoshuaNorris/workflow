//! What a connection sends back for work it handed to another thread.
//!
//! Split out of `serve.rs` when that file reached the 500-line limit (Rule 3).
//! The seam is the honest one: nothing here touches the connection, only what
//! the answer to a finished job says.

use std::io;
use std::sync::Arc;

use tokio::sync::mpsc;

use wf_core::proto::{Carry, EntityId, Event};

use crate::daemon::Daemon;

/// Register a folder, and say so when there was nothing to do.
///
/// The daemon's own `add_project` is idempotent — a daemon restarted in a
/// directory it already knows must find its project rather than grow a second
/// one. A person pressing "add a project" on one that is already there has
/// asked a different question, and deserves the answer to it.
///
/// An agent's project is a different project from its folder's ordinary one,
/// so the folder being in the list already does not stop one being added.
pub(super) fn add_project(daemon: &Arc<Daemon>, path: &str, agent: &str) -> io::Result<EntityId> {
    let path = std::path::Path::new(path);
    let agent = agent.trim();
    if daemon.project_as(path, agent).is_some() {
        return Err(io::Error::other(if agent.is_empty() {
            format!("{} is already in the list", path.display())
        } else {
            format!("{agent} in {} is already in the list", path.display())
        }));
    }
    daemon.add_project_as(path, agent)
}

/// What the record of working time says about `from` to `to`, sent back to
/// the one who asked. It may mean reading files, which is not for the thread
/// that answers everyone else.
pub(super) fn report_time(daemon: Arc<Daemon>, out: mpsc::Sender<Event>, from: u64, to: u64) {
    tokio::spawn(async move {
        let made = tokio::task::spawn_blocking(move || daemon.time_report(from, to)).await;
        let event = match made {
            Ok(report) => Event::Time(report),
            Err(_) => Event::Error {
                message: "could not read the record of working time".to_string(),
            },
        };
        let _ = out.send(event).await;
    });
}

/// Move a session between machines: ssh, git and a good deal of disk, so on a
/// thread of its own. It goes on if the client that asked goes away, and the
/// log says how it ended for that case.
pub(super) fn carry(out: mpsc::Sender<Event>, what: Carry) {
    tokio::spawn(async move {
        let to = what.to.machine.clone();
        let done = tokio::task::spawn_blocking(move || crate::carry::hub::session(&what)).await;
        let event = answer(done, Event::Carried);
        match &event {
            Event::Error { message } => {
                crate::log(format_args!("a session did not move: {message}"));
            }
            _ => crate::log(format_args!("a session moved to {to:?}")),
        }
        let _ = out.send(event).await;
    });
}

/// Which conversation is behind a session, for the program packing it up.
pub(super) fn where_kept(daemon: &Daemon, session: EntityId) -> Event {
    match daemon.where_kept(session) {
        Ok(kept) => Event::Kept(kept),
        Err(e) => Event::Error {
            message: e.to_string(),
        },
    }
}

/// Run a job on a thread where blocking is allowed, and tell the one who asked
/// only when it did not work: whatever it changed, every client hears about
/// from the tree.
pub(super) fn in_background<T: Send + 'static>(
    out: mpsc::Sender<Event>,
    job: impl FnOnce() -> io::Result<T> + Send + 'static,
) {
    tokio::spawn(async move {
        if let Err(message) = trouble(tokio::task::spawn_blocking(job).await) {
            let _ = out.send(Event::Error { message }).await;
        }
    });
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
