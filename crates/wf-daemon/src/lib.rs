//! The background process: it holds the sessions, and clients connect to it.
//!
//! What it has: the local socket open to this user alone, a handshake, the tree
//! as a snapshot and then changes, sessions whose screens are emulated here and
//! sent as they change, the projects and checkouts a person manages, and a file
//! the next daemon reads to find them again.
//!
//! * [`agent`] — supervised sessions: starting one, hearing from it, talking
//!   to it, and putting its worktree away. Layer 4 used, never defined.
//! * [`projects`] — the rows a person manages: adding a project, forgetting
//!   one, and what git says is under it.
//! * [`mcp`] — `wf-daemon mcp`: the projects and sessions as tools an agent
//!   can use (M3.31).
//! * [`moving`] — moving a project's folder, with git's links to it and its
//!   conversations, all or nothing.
//! * [`asking`] — `wf-daemon move`: asking the daemon already serving here to
//!   move one, from a script.
//! * [`carry`] — moving a session, or sending a file, to another machine
//!   (M3.29).
//! * [`conversations`] — the conversations on disk for each project, as rows
//!   that can be picked up.
//! * [`restart`] — starting a session again once it has ended.
//! * [`reconcile`] — git having the last word on that, every two seconds.
//! * [`reap`] — letting go of what finished sessions still hold.
//! * [`store`] — what survives the daemon.
//! * [`shell`] — which program a session runs.
//! * [`session`] — one child under a PTY, with its screen beside it.
//! * [`contain`] — what its processes are held in, and how they are let go.
//! * [`lifecycle`] — ending sessions, and letting go of the ended ones.
//! * [`console`] — which pseudoconsole is behind them, on Windows.
//! * [`daemon`] — the world: entities, sessions, and the stream of changes.
//! * [`serve`] — one client connection.
//! * [`relay`] — the daemon's socket on stdin and stdout, for the app on
//!   another machine, which reaches it over ssh (M3.21).
//! * [`diary`] — the record of working time, and its arithmetic (M2.9).
//! * [`timekeeping`] — what the daemon tells that record, and when.

pub mod agent;
pub mod archiving;
pub mod asking;
pub mod boxes;
pub mod carry;
pub mod console;
pub mod contain;
pub mod conversations;
pub mod daemon;
pub mod diary;
pub mod lifecycle;
pub mod mcp;
pub mod moving;
pub mod projects;
pub mod reap;
pub mod reconcile;
pub mod relay;
pub mod restart;
pub mod serve;
pub mod session;
pub mod shell;
pub mod store;
pub mod timekeeping;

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

/// Accept clients until `stop` resolves — or until a client asks the daemon to
/// stop — then close every connection and end every session, which is what a
/// client sees of a daemon exiting whether or not the process goes with it.
pub async fn run(mut listener: Listener, daemon: Arc<Daemon>, stop: impl Future<Output = ()>) {
    tokio::pin!(stop);
    let mut clients = JoinSet::new();
    loop {
        tokio::select! {
            () = daemon.stopped() => break,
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
