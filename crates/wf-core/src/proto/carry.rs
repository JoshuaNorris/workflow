//! Moving a session to another machine (M3.29), as the app and a daemon say it.

use serde::{Deserialize, Serialize};

use super::EntityId;
use crate::links::Place;

/// Move a session from one copy of its project to another: the conversation,
/// and the work that belongs to it. Asked of **this** machine's daemon, which
/// reaches both ends.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Carry {
    pub from: Place,
    /// The session, by the id **its own daemon** knows it by. Not an id of the
    /// daemon being asked, which is why nothing on the way may tag it.
    pub session: EntityId,
    pub to: Place,
}

/// What a daemon knows about the conversation behind one of its sessions: what
/// packing it up needs, and what only the daemon holding it can say.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Kept {
    pub session: EntityId,
    /// The conversation's own id.
    pub conversation: String,
    /// The project's folder, which its transcript is filed under.
    pub folder: String,
    /// The config directory of the account it belongs to.
    pub config: String,
    pub status: String,
    /// Whether it runs in a checkout of its own rather than in the project.
    pub in_checkout: bool,
}

/// A session that was moved.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Carried {
    /// The machine it is on now, as [`Place::machine`] names one.
    pub machine: String,
    /// What did not come with it, each with why, for a person to read.
    pub left: Vec<String>,
}
