//! The background process: it holds the sessions, and clients connect to it.
//!
//! This is the thin slice of Layer 2 that M3.5 pulled forward — enough for the
//! TUI to show a real session that outlives it, and nothing else. What it has:
//! the local socket open to this user alone, a handshake, the tree as a
//! snapshot and then changes, and sessions whose screens are emulated here and
//! sent as they change. What it does not have yet is recorded against M3.5 in
//! `docs/plan/03-tui.md`: adding projects, worktrees, persistence, auto-start.
//!
//! * [`agent`] — supervised sessions: starting one, hearing from it, talking
//!   to it, and putting its worktree away. Layer 4 used, never defined.
//! * [`shell`] — which program a session runs.
//! * [`session`] — one child under a PTY, with its screen beside it.
//! * [`daemon`] — the world: entities, sessions, and the stream of changes.
//! * [`serve`] — one client connection.

pub mod agent;
pub mod daemon;
pub mod serve;
pub mod session;
pub mod shell;

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinSet;

use wf_agent::hooks::Hooks;
use wf_core::proto::EntityId;
use wf_core::transport::Listener;

pub use daemon::Daemon;
pub use shell::Shell;

/// How often a held `Stop` is looked at again.
///
/// Nothing else needs a timer: every other transition is an event. This one
/// exists because the thing it waits for — a subagent that never reported back
/// — is defined by nothing happening.
pub const TICK: Duration = Duration::from_secs(60);

/// Hear from the agents, and look in on them now and then.
pub async fn agents(daemon: Arc<Daemon>, mut hooks: Hooks) {
    let mut tick = tokio::time::interval(TICK);
    // The first tick is immediate, and there is nothing to look at yet.
    tick.tick().await;
    loop {
        tokio::select! {
            report = hooks.recv() => match report {
                Some((agent, event)) => daemon.on_hook(EntityId(agent), event),
                // The listener has gone; so has anything it would have said.
                None => return,
            },
            _ = tick.tick() => daemon.tick(),
        }
    }
}

/// Accept clients until `stop` resolves, then close every connection and end
/// every session — what a client sees of a daemon exiting, whether or not the
/// process goes with it.
pub async fn run(mut listener: Listener, daemon: Arc<Daemon>, stop: impl Future<Output = ()>) {
    tokio::pin!(stop);
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            conn = listener.accept() => match conn {
                Ok(stream) => {
                    clients.spawn(serve::serve(stream, daemon.clone()));
                }
                // One client failing to connect is that client's problem; the
                // listener has already put up the next instance.
                Err(e) => log(format_args!("accept failed: {e}")),
            },
            // Reap finished connections so the set does not grow for ever.
            Some(_) = clients.join_next(), if !clients.is_empty() => {}
            () = &mut stop => break,
        }
    }
    clients.shutdown().await;
    drop(listener);
    daemon.shutdown();
}

/// One line on stderr. The daemon is started by hand in a terminal of its own
/// until auto-start lands, and this is what that terminal shows.
pub fn log(what: std::fmt::Arguments) {
    eprintln!("wf-daemon: {what}");
}

/// Why a bind failed, in words for the person who started the daemon.
pub fn bind_error(name: &str, e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::AddrInUse {
        format!("already running on {name}")
    } else {
        format!("cannot listen on {name}: {e}")
    }
}
