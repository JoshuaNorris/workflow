//! The background process: it holds the sessions, and clients connect to it.
//!
//! This is the thin slice of Layer 2 that M3.5 pulled forward — enough for the
//! TUI to show a real session that outlives it, and nothing else. What it has:
//! the local socket open to this user alone, a handshake, the tree as a
//! snapshot and then changes, and sessions whose screens are emulated here and
//! sent as they change. What it does not have yet is recorded against M3.5 in
//! `docs/plan/03-tui.md`: adding projects, worktrees, persistence, auto-start.
//!
//! * [`shell`] — which program a session runs.
//! * [`session`] — one child under a PTY, with its screen beside it.
//! * [`daemon`] — the world: entities, sessions, and the stream of changes.
//! * [`serve`] — one client connection.

pub mod daemon;
pub mod serve;
pub mod session;
pub mod shell;

use std::future::Future;
use std::io;
use std::sync::Arc;

use tokio::task::JoinSet;

use wf_core::transport::Listener;

pub use daemon::Daemon;
pub use shell::Shell;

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
