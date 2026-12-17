//! What the client does with a request made while the link is down. Split out
//! of `proto.rs` at the 500-line limit (Rule 3): this is the client's policy
//! about the messages, not part of the wire, so nothing here is serialised.

use super::Request;

/// What becomes of a request made while there is no daemon to send it to.
///
/// The client keeps one connection open for as long as it runs and dials again
/// the moment it drops, so "disconnected" is normally a second or two rather
/// than a state anyone sits in. What is at stake is only what happens to
/// something asked for inside that window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keep {
    /// Dropped. A key typed at nothing really is stale by the time there is
    /// something to type at, and the rest of these the client asks again for
    /// itself as soon as the link is back.
    WhileConnected,
    /// Held across the reconnect and sent when the link is up. A person
    /// confirmed or chose this and was given no other sign that it happened,
    /// so it is not the client's to throw away. The words are what they are
    /// told if it never gets through.
    UntilSent(&'static str),
}

impl Request {
    /// Which of the two this is.
    ///
    /// **Exhaustive on purpose.** A message added to the wire does not compile
    /// until it has chosen a side, which is the only way the next one is not
    /// silently thrown away at the first blip — which is how this was found.
    pub fn keep(&self) -> Keep {
        match self {
            // The link says its own hello on every connection it makes.
            Request::Hello { .. } => Keep::WhileConnected,
            // Asked again the moment the link is up, and the snapshot that
            // answers it re-attaches the pane and re-sizes it.
            Request::Subscribe
            | Request::Attach { .. }
            | Request::Detach { .. }
            | Request::Resize { .. } => Keep::WhileConnected,
            // Keys, and scrollback for a screen about to be redrawn from a
            // fresh snapshot anyway.
            Request::Input { .. } | Request::History { .. } => Keep::WhileConnected,
            Request::Start { .. } => Keep::UntilSent("starting that agent"),
            Request::Prompt { .. } => Keep::UntilSent("sending that prompt"),
            Request::StartAgain { .. } => Keep::UntilSent("starting that session again"),
            Request::Archive { .. } | Request::ArchiveAnyway { .. } => {
                Keep::UntilSent("archiving that conversation")
            }
            // Asked for to be looked at: if the link was down, the person is
            // still at the screen and presses it again.
            Request::ListArchived { .. } => Keep::WhileConnected,
            Request::Unarchive { .. } => Keep::UntilSent("bringing that conversation back"),
            Request::SetWaiting { .. } => Keep::UntilSent("marking that session as waiting"),
            Request::SetMuted { .. } => Keep::UntilSent("muting that"),
            Request::Reclaim { .. } => Keep::UntilSent("putting that checkout away"),
            Request::AddProject { .. } => Keep::UntilSent("adding that project"),
            Request::Forget { .. } => Keep::UntilSent("forgetting that project"),
            Request::MoveProject { .. } => Keep::UntilSent("moving that project's folder"),
            Request::SetIsolated { .. } => Keep::UntilSent("changing that project's setting"),
            Request::SetLater { .. } => Keep::UntilSent("moving that project"),
            Request::SetArchived { .. } => Keep::UntilSent("archiving that project"),
            Request::SetPriority { .. } => Keep::UntilSent("marking that project"),
            Request::SetElsewhere { .. } => Keep::UntilSent("marking that project"),
            Request::SetAccount { .. } => Keep::UntilSent("changing that project's account"),
            Request::OrderProjects { .. } => Keep::UntilSent("putting the projects in that order"),
            Request::Carry(_) => Keep::UntilSent("moving that session"),
            // Asked by a program on its own connection, never by the app.
            Request::WhereKept { .. } => Keep::WhileConnected,
            // Asked for to be looked at, like the archived list.
            Request::Time { .. } => Keep::WhileConnected,
            // Never sent through the link at all: the binary writes this one
            // itself, on its way out, because it has to be on the socket
            // before the process goes. One held and delivered later would stop
            // a daemon the person had since gone back to using.
            Request::Shutdown => Keep::WhileConnected,
        }
    }
}
