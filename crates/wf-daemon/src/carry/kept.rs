//! What only the daemon holding a session can say or do about it: which
//! conversation is behind it, and putting that away. And the small client that
//! asks it, for a `carry` verb run beside it.

use std::io;

use wf_agent::conversations;
use wf_core::proto::{Entity, EntityId, Event, Kept, Request};
use wf_core::{codec, transport, WIRE_FINGERPRINT};

use crate::daemon::Daemon;

impl Daemon {
    /// Which conversation is behind this session, and where it is kept.
    pub fn where_kept(&self, session: EntityId) -> io::Result<Kept> {
        let gone = || io::Error::other("that session is no longer in the list");
        let (parent, status) = self
            .with_world(|entities| {
                entities.iter().find_map(|e| match e {
                    Entity::Session(s) if s.id == session => Some((s.parent, s.status.clone())),
                    _ => None,
                })
            })
            .ok_or_else(gone)?;
        let (project, _) = self.locate(parent)?;
        let row = self.project_row_of(project).ok_or_else(gone)?;
        let conversation = self
            .past_of(session)
            .map(|past| past.uuid)
            .or_else(|| {
                let agents = self.agents.lock().expect("agents lock");
                agents.get(&session).map(|agent| agent.uuid.clone())
            })
            .ok_or_else(|| io::Error::other("that is not a conversation, so it cannot be moved"))?;
        let config = self
            .config_dir_of(&row, self.registry().as_ref())
            .or_else(conversations::config_dir)
            .ok_or_else(|| io::Error::other("there is nowhere conversations are kept"))?;
        Ok(Kept {
            session,
            conversation,
            folder: row.path,
            config: config.display().to_string(),
            status,
            in_checkout: parent != project,
        })
    }
}

/// Ask this machine's daemon, from a thread where blocking is allowed, and
/// wait for the first event `answer` takes.
fn ask<T>(req: Request, answer: impl Fn(Event) -> Option<io::Result<T>>) -> io::Result<T> {
    let asking = async {
        let address = transport::address(&transport::instance());
        let stream = transport::connect(&address)
            .await
            .map_err(|_| io::Error::other("the Workflow daemon is not running there"))?;
        let (mut r, mut w) = tokio::io::split(stream);
        let fingerprint = WIRE_FINGERPRINT;
        codec::write(&mut w, &Request::Hello { fingerprint }).await?;
        codec::write(&mut w, &Request::Subscribe).await?;
        let mut asked = Some(req);
        loop {
            let event = codec::read::<_, Event>(&mut r)
                .await?
                .ok_or_else(|| io::Error::other("the Workflow daemon there hung up"))?;
            match event {
                Event::Incompatible { .. } => {
                    return Err(io::Error::other(
                        "the Workflow daemon there is out of date; run `cargo rebuild`",
                    ))
                }
                Event::Welcome { .. } => {}
                Event::Snapshot { .. } => {
                    if let Some(req) = asked.take() {
                        codec::write(&mut w, &req).await?;
                    }
                }
                event => {
                    if let Some(answer) = answer(event) {
                        return answer;
                    }
                }
            }
        }
    };
    tokio::runtime::Handle::current().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(60), asking)
            .await
            .unwrap_or_else(|_| Err(io::Error::other("the Workflow daemon there did not answer")))
    })
}

pub fn of(session: EntityId) -> io::Result<Kept> {
    ask(Request::WhereKept { session }, |event| match event {
        Event::Kept(kept) if kept.session == session => Some(Ok(kept)),
        Event::Error { message } => Some(Err(io::Error::other(message))),
        _ => None,
    })
}

/// End whatever is running this session and put its conversation away.
/// Returns when its row has gone, which is just before its transcript has.
pub fn put_away(session: EntityId) -> io::Result<()> {
    ask(Request::Archive { session }, |event| match event {
        Event::Removed(id) if id == session => Some(Ok(())),
        Event::Error { message } => Some(Err(io::Error::other(message))),
        _ => None,
    })
}
