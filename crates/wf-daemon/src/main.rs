//! `wf-daemon`: listen, start one shell, serve until Ctrl+C.
//!
//! Started by hand, in a terminal of its own, until auto-start (L2 M2.1)
//! lands: `cargo daemon`. Adding projects is not built yet either, so it holds
//! one project — the directory it was started in — with one shell in it.

use std::process::ExitCode;

use wf_core::transport;
use wf_daemon::{bind_error, log, run, Daemon, Shell};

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
    let shell = Shell::detect();
    if let Err(e) = daemon.start_session(project, &shell, &cwd) {
        // Still worth serving: the client shows the project, and says why the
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
