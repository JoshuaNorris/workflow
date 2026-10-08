//! What a session's status string may say.
//!
//! The daemon carries a session's status as an opaque string and Layer 3 looks
//! it up in the harness's table, which is the seam that keeps "what a status
//! means" out of both of them. The *spellings*, though, have to agree across
//! three crates, and they were literals in two of them — so they live here,
//! where the rest of the shared vocabulary does.
//!
//! This is not the harness's table. Rank, label, colour and glyph are Layer 3's
//! to draw and Layer 4's to decide; an id nobody here knows still renders, as
//! the harness's idlest state.

/// Launched, and not a word from it yet.
pub const FRESH: &str = "fresh";
/// Working: a turn is in flight, or a subagent still is.
pub const RUNNING: &str = "running";
/// Stopped, and waiting for a person — a permission it needs, a question it
/// asked, or a prompt it has been sitting at.
pub const NEEDS_FEEDBACK: &str = "needs_feedback";
/// Marked as working, and yet nothing has come out of it for a long time.
///
/// What a cancelled turn looks like from outside: no hook fires when a person
/// presses Esc and the CLI sends no progress sequence either (T11, T18), so
/// the only thing left to notice is the silence. It deliberately does not say
/// "finished" — we do not know that — and it is the one status here that is a
/// guess rather than a report.
pub const STALLED: &str = "stalled";
/// The turn ended and nobody has looked at it yet.
pub const FINISHED_UNREAD: &str = "finished_unread";
/// The turn ended and someone has since attached to it.
pub const FINISHED: &str = "finished";
/// Broken rather than waiting: the model errored the turn out — rate limited,
/// overloaded, out of credit. A dot of its own, because "your agent is stuck"
/// and "your agent wants you" are not the same news.
pub const FAILED: &str = "failed";
/// The process has gone.
pub const TERMINATED: &str = "terminated";
/// Marked by a person as waiting on something outside the app. Never sent by
/// the daemon as a status: the row carries a flag, and the client draws this
/// in place of the quiet states the flag covers.
pub const WAITING: &str = "waiting";
/// A conversation with nothing running: it is on disk and can be picked up.
pub const PAST: &str = "saved";
/// A conversation that is running in another window, which this app can list
/// and cannot take over — a second copy of it would write over the first.
pub const ELSEWHERE: &str = "elsewhere";
/// What Layer 3 paints everything when the daemon stops answering. Never sent
/// over the wire — the daemon that would send it is the one that is missing.
pub const DISCONNECTED: &str = "disconnected";
