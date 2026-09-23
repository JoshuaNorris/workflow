//! `wf-daemon`: listen, hold the sessions, serve until Ctrl+C.
//!
//! Started by hand, in a terminal of its own, until auto-start (L2 M2.1)
//! lands: `cargo daemon`. Adding projects is not built yet either, so it holds
//! one project — the directory it was started in — with a shell in it, any
//! worktree it already has, and whatever agents are started from the UI.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use wf_agent::hooks::HookServer;
use wf_agent::worktree;
use wf_core::proto::{Entity, EntityId, Worktree as WorktreeRow};
use wf_core::transport;
use wf_daemon::{agents, bind_error, log, run, Daemon, Shell};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let name = transport::address(&transport::instance());
    let listener = match transport::bind(&name) {
        Ok(listener) => listener,
        Err(e) => {
            log(format_args!("{}", bind_error(&name, &e)));
            return ExitCode::FAILURE;
        }
    };

    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(e) => {
            log(format_args!("no working directory: {e}"));
            return ExitCode::FAILURE;
        }
    };
    let daemon = Daemon::new();
    let project = daemon.add_project(&cwd);
    adopt_worktrees(&daemon, project, &cwd);
    hook_channel(&daemon).await;

    let shell = Shell::detect();
    if let Err(e) = daemon.start_session(project, &shell.name(), &shell.spawn(&cwd)) {
        // Still worth serving: the client shows the project, and why the
        // session is missing is a question for this terminal.
        log(format_args!("could not start {}: {e}", shell.program));
    }

    log(format_args!(
        "pid {} listening on {name}, serving {}",
        std::process::id(),
        cwd.display()
    ));
    run(listener, daemon, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await;
    log(format_args!("stopped"));
    ExitCode::SUCCESS
}

/// Worktrees this repository already has get a row each, marked as none of our
/// business to remove — whoever cut them by hand is still using them.
fn adopt_worktrees(daemon: &Arc<Daemon>, project: EntityId, cwd: &Path) {
    let root = worktree::root(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let Ok(found) = worktree::list(&root) else {
        return;
    };
    for cut in found.iter().filter(|c| c.path != root) {
        daemon.insert_worktree(|id| {
            Entity::Worktree(WorktreeRow {
                id,
                project,
                name: cut.branch.clone(),
                path: cut.path.display().to_string(),
                ours: false,
            })
        });
    }
}

/// Take a loopback port for agents to report on, and start listening.
///
/// A daemon with no hook channel still works: agents launch, and their rows
/// show what a process can show. It is worth one line in this terminal, though,
/// because the missing dot is otherwise a mystery.
async fn hook_channel(daemon: &Arc<Daemon>) {
    match HookServer::bind().await {
        Ok((server, hooks, listener)) => {
            log(format_args!("hooks on 127.0.0.1:{}", server.port()));
            daemon.with_hooks(Arc::clone(&server));
            tokio::spawn(server.run(listener));
            tokio::spawn(agents(Arc::clone(daemon), hooks));
        }
        Err(e) => log(format_args!(
            "no hook channel ({e}); agents will run but will not say what they are doing"
        )),
    }
}
