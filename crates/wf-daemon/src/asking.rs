//! `wf-daemon move <folder> <to>`: asking the daemon serving here to move a
//! project, from a script. And `wf-daemon same-wire`, asking it only whether it
//! speaks this build's wire ([`same_wire`]).
//!
//! The cleanup that tidies this machine moves folders, and a folder that is a
//! project here cannot be moved behind the daemon's back: the daemon keeps its
//! path in memory and writes it out again on every change, so an edit to the
//! saved file is lost, and a move in Explorer leaves the row pointing at
//! nothing. So the script asks, the way the app asks — a client of the daemon
//! already running, like [`crate::relay`], which never binds, never starts a
//! daemon and never touches the store.
//!
//! **The exit code is the answer**, so a script needs no parsing:
//!
//! | code | meaning |
//! |---|---|
//! | 0 | moved |
//! | 1 | refused or failed, and nothing moved; the reason is on stderr |
//! | 2 | not asked properly |
//! | 3 | that folder is not a project here — move it any way you like |
//! | 4 | no daemon to ask, or one built from different code |

use std::io;
use std::path::Path;

use tokio::io::{AsyncRead, AsyncWrite};

use wf_core::codec;
use wf_core::proto::{Entity, EntityId, Event, Request};
use wf_core::transport;
use wf_core::WIRE_FINGERPRINT;

use crate::projects::same_path;

/// What came of asking.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Moved,
    Refused(String),
    NotAProject,
    NoDaemon(String),
}

impl Outcome {
    pub fn code(&self) -> u8 {
        match self {
            Outcome::Moved => 0,
            Outcome::Refused(_) => 1,
            Outcome::NotAProject => 3,
            Outcome::NoDaemon(_) => 4,
        }
    }
}

/// Ask the daemon at `address` to move the project on `folder` to `to`.
pub async fn move_project(address: &str, folder: &Path, to: &Path) -> Outcome {
    let stream = match transport::connect(address).await {
        Ok(stream) => stream,
        Err(e) => {
            return Outcome::NoDaemon(format!(
                "the Workflow daemon is not running ({address}): {e}"
            ))
        }
    };
    match ask(stream, folder, to).await {
        Ok(outcome) => outcome,
        Err(e) => Outcome::NoDaemon(format!("the daemon stopped answering: {e}")),
    }
}

async fn ask<S>(stream: S, folder: &Path, to: &Path) -> io::Result<Outcome>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let (mut r, mut w) = tokio::io::split(stream);
    let fingerprint = WIRE_FINGERPRINT;
    codec::write(&mut w, &Request::Hello { fingerprint }).await?;
    match next(&mut r).await? {
        Event::Welcome { .. } => {}
        Event::Incompatible { .. } => {
            return Ok(Outcome::NoDaemon(
                "the daemon running is built from different code; restart the app \
                 (`cargo rebuild`) and ask again"
                    .into(),
            ))
        }
        other => return Err(unexpected(&other)),
    }
    codec::write(&mut w, &Request::Subscribe).await?;
    let project = match next(&mut r).await? {
        Event::Snapshot { entities } => project_on(&entities, folder),
        other => return Err(unexpected(&other)),
    };
    let Some(project) = project else {
        return Ok(Outcome::NotAProject);
    };
    let to = to.display().to_string();
    codec::write(&mut w, &Request::MoveProject { project, to }).await?;
    // The tree goes on changing while the move runs, and this connection is
    // subscribed to it; only the answer to this request ends the wait.
    loop {
        match next(&mut r).await? {
            Event::Moved { project: moved } if moved == project => return Ok(Outcome::Moved),
            Event::Error { message } => return Ok(Outcome::Refused(message)),
            _ => {}
        }
    }
}

/// Whether the daemon at `address` speaks this binary's wire: `Some(true)` if
/// it says welcome, `Some(false)` if it says incompatible, `None` if nothing
/// answered. `wf-daemon same-wire` runs it, after a new build is installed and
/// before deciding whether the daemon running has to be restarted for it.
pub async fn same_wire(address: &str) -> Option<bool> {
    let stream = transport::connect(address).await.ok()?;
    let (mut r, mut w) = tokio::io::split(stream);
    let fingerprint = WIRE_FINGERPRINT;
    codec::write(&mut w, &Request::Hello { fingerprint })
        .await
        .ok()?;
    match next(&mut r).await.ok()? {
        Event::Welcome { .. } => Some(true),
        Event::Incompatible { .. } => Some(false),
        _ => None,
    }
}

/// The ordinary project registered on this folder, however it is spelled —
/// not an agent's project on it.
fn project_on(entities: &[Entity], folder: &Path) -> Option<EntityId> {
    let folder = crate::projects::tidy(folder).unwrap_or_else(|_| folder.to_path_buf());
    entities.iter().find_map(|e| match e {
        Entity::Project(p) if same_path(&p.path, &folder) && p.agent.is_empty() => Some(p.id),
        _ => None,
    })
}

async fn next<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Event> {
    codec::read::<_, Event>(r)
        .await?
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "the daemon hung up"))
}

fn unexpected(event: &Event) -> io::Error {
    io::Error::other(format!("the daemon said something out of turn: {event:?}"))
}
