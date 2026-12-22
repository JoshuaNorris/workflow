//! What the two ends of a moved session are asked and answer, one function to
//! each verb. The work is in [`super::source`] and [`super::dest`].

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};

use wf_agent::conversations::only_notes;
use wf_core::proto::{EntityId, Project};

use super::dest::Dest;
use super::paths::Origin;
use super::repo::{Checkout, Sent};
use super::source::Source;
use super::{fail, kept, say, Scratch};
use crate::store::{Json, Store};

/// The folders beside `projects` that keep something for a conversation, by
/// its id: what a file was before each edit, and its task list.
pub(super) const HISTORY: [&str; 2] = ["file-history", "tasks"];

#[derive(Serialize, Deserialize)]
pub struct Find {
    pub session: EntityId,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Found {
    pub conversation: String,
    pub checkouts: Vec<Checkout>,
}

/// Which project, on the machine being asked.
#[derive(Clone, Serialize, Deserialize)]
pub struct Where {
    pub path: String,
    pub agent: String,
}

#[derive(Serialize, Deserialize)]
pub struct Look {
    pub project: Where,
    pub checkouts: Vec<Checkout>,
}

#[derive(Serialize, Deserialize)]
pub struct Out {
    pub session: EntityId,
    pub checkouts: Vec<Checkout>,
    /// The commits the other end has, for each.
    pub have: Vec<Vec<String>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct TakenIn {
    pub left: Vec<String>,
    /// How long the conversation was when it was packed.
    pub length: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Away {
    pub session: EntityId,
    pub conversation: String,
    pub length: u64,
}

/// One thing in the stream.
#[derive(Serialize, Deserialize)]
pub(super) enum What {
    /// First: what the rest is. Its bytes are a [`List`].
    List,
    /// The commits for the checkout with this number.
    Bundle(usize),
    /// The conversation itself.
    Transcript,
    /// Kept beside it: what its tools printed, its subagents.
    Beside(String),
    History {
        kind: String,
        rel: String,
    },
    File {
        origin: Origin,
        exec: bool,
    },
}

#[derive(Serialize, Deserialize)]
pub(super) struct List {
    pub conversation: String,
    pub sent: Vec<Sent>,
    pub left: Vec<String>,
}

/// This machine's projects, as they are saved.
pub fn projects() -> Vec<Project> {
    Json::at(wf_core::dirs::state_file()).load().projects
}

pub fn find(asked: &Find) -> io::Result<Found> {
    let source = Source::of(asked.session)?;
    Ok(Found {
        checkouts: source.checkouts()?,
        conversation: source.id,
    })
}

pub fn look(asked: &Look) -> io::Result<Vec<Vec<String>>> {
    Dest::of(&asked.project)?.have(&asked.checkouts)
}

pub fn out(asked: &Out, out: &mut impl Write) -> io::Result<()> {
    let mut started = false;
    let packed = Scratch::new("out").and_then(|scratch| {
        let source = Source::of(asked.session)?;
        source.pack(&asked.checkouts, &asked.have, &scratch.0, || {
            say(&mut *out, Ok(()))?;
            started = true;
            Ok(&mut *out)
        })
    });
    match packed {
        Err(e) if !started => say::<()>(out, Err(e)),
        packed => packed,
    }
}

pub fn take_in(asked: &Where, from: &mut impl Read) -> io::Result<TakenIn> {
    let scratch = Scratch::new("in")?;
    Dest::of(asked)?.take_in(from, &scratch.0)
}

/// Put a moved conversation away, unless something was said in it since it was
/// packed: that would be left behind, and nobody would know.
pub fn away(asked: &Away) -> io::Result<()> {
    let source = Source::of(asked.session)?;
    if source.id != asked.conversation {
        return fail("that row is another conversation now");
    }
    let transcript = source.transcript();
    let now = std::fs::read(&transcript)?;
    let since = usize::try_from(asked.length)
        .ok()
        .and_then(|from| now.get(from..));
    if !since.is_some_and(only_notes) {
        return fail("something more was said in it while it was being moved");
    }
    // Without it a move back can only be more careful, so it is no reason to
    // leave the session in two places.
    let _ = source.leave();
    kept::put_away(asked.session)?;
    // The row goes first and the transcript follows, once whatever was running
    // it has ended.
    for _ in 0..300 {
        if !transcript.exists() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    fail("its conversation could not be put away")
}
