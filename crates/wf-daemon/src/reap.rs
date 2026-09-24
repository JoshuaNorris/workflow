//! Letting go of what finished sessions are still holding (L2 M2.6).
//!
//! A session that has ended is still worth a row — its last screen is often
//! the reason anyone is looking at it, and an agent's conversation can be
//! picked up from it — so nothing is removed here. What is let go is what
//! nobody can read any more: the screen, the scrollback, and the
//! pseudoconsole behind them, which on Windows is a console host process of
//! its own rather than just memory.
//!
//! **Keyed on watching, as the plan asked, and on having ended, which it did
//! not.** Nebula reaps live sessions that nobody has looked at for a while;
//! here a live session is never touched, whatever it costs. The whole point of
//! this app is an agent working with nobody watching, and reaping one for
//! being unwatched would end the work it was left to do.
//!
//! The plan's "worktree in view" exemption is dropped, as it said to drop it:
//! what is in view is the client's business, and the daemon's answer would be
//! wrong for the second client anyway.

use std::sync::Arc;
use std::time::Duration;

use crate::daemon::Daemon;

/// How long a finished session nobody is watching keeps its screen.
///
/// Half an hour: long enough that coming back to read what an agent said is
/// the normal case, short enough that a machine left overnight is not holding
/// a hundred dead terminals. `WORKFLOW_IDLE_SECS` overrides it, which is what
/// makes a test about this take a second rather than half an hour.
pub fn after() -> Duration {
    match std::env::var("WORKFLOW_IDLE_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        Some(secs) => Duration::from_secs(secs),
        None => Duration::from_secs(30 * 60),
    }
}

/// How often to look. A quarter of the idle time, so a shortened idle is still
/// noticed promptly, and never more than a minute apart or less than one
/// second — this is a sweep over a handful of sessions, not work.
pub fn every() -> Duration {
    (after() / 4).clamp(Duration::from_secs(1), Duration::from_secs(60))
}

/// Keep looking, for as long as the daemon runs.
///
/// **On a blocking thread**, because letting go closes a pseudoconsole and
/// that waits for a console host to drain and exit. The daemon's runtime is a
/// single thread; a sweep done on it would stop every pane on the screen for
/// as long as it took.
pub async fn reap(daemon: Arc<Daemon>) {
    loop {
        tokio::time::sleep(every()).await;
        let sweeping = Arc::clone(&daemon);
        let done = tokio::task::spawn_blocking(move || sweeping.let_go_of_idle(after())).await;
        for id in done.unwrap_or_default() {
            crate::log(format_args!(
                "let go of session {}: finished, and nobody has looked at it",
                id.0
            ));
        }
    }
}
