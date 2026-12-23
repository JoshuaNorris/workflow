//! The person's yes, before an agent ends running work or deletes a working
//! copy.
//!
//! In the same window a secret is asked about in ([`consent`]), on the
//! desktop's screen, whichever machine the agent is on: the session asking
//! could answer anything it was asked itself. A box leaves the question for
//! the desktop the way it leaves a file to send ([`outbox`]).

use std::io;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::carry::consent;
use crate::carry::outbox;
use crate::carry::send::Outcome;

/// How long a question waits for an answer before it counts as no.
pub const PATIENCE: Duration = Duration::from_secs(10 * 60);

/// What an agent wants to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approve {
    /// The thing itself: "Archive the session …".
    pub what: String,
    /// What goes with it.
    pub costs: String,
}

impl Approve {
    /// Ask on this machine's screen, for an agent on `machine`.
    pub fn put_to_them(&self, machine: &str) -> io::Result<bool> {
        let question = format!(
            "An agent on {machine} asks to do this:\n\n{}\n{}\n\nOK allows it. Cancel refuses.",
            consent::shown(&self.what)?,
            consent::shown(&self.costs)?,
        );
        consent::ask(consent::ACTION, question, Some(PATIENCE))
    }

    /// Ask from a box, on the desktop's screen.
    pub fn put_to_the_desktop(&self) -> io::Result<bool> {
        match outbox::settle(self, PATIENCE)? {
            Outcome::Agreed => Ok(true),
            Outcome::Refused => Ok(false),
            Outcome::Failed(why) => Err(io::Error::other(why)),
            other => Err(io::Error::other(format!(
                "an answer to something else: {other:?}"
            ))),
        }
    }
}
