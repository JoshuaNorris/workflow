//! `wf-daemon`: listen, hold the sessions, serve until asked to stop.
//!
//! Normally started by the app itself (L2 M2.1), which spawns it detached and
//! points its output at a log file. `cargo daemon` still starts one by hand in
//! a terminal of its own, which is the better place to be while working on the
//! daemon itself: the same lines go to the terminal instead.
//!
//! It holds the projects it was shown last time, the directory it was started
//! in if that is not already one of them, whatever checkouts git says are under
//! any of them, and whatever agents are started from the app. **No shell**
//! unless `WORKFLOW_SHELL` names one: a project lists its conversations, and a
//! plain shell among them belongs to no account and is nobody's conversation.

use std::process::ExitCode;
use std::sync::Arc;

use wf_agent::hooks::HookServer;
use wf_core::{dirs, transport};
use wf_daemon::asking::Outcome;
use wf_daemon::store::Json;
use wf_daemon::{agents, bind_error, log, reap, reconcile, run, Daemon, Shell};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let name = transport::address(&transport::instance());
    // `wf-daemon relay`: not a daemon at all, but a client of the one already
    // serving here, on stdin and stdout — what the app on another machine
    // dials over ssh (M3.21). Before anything else, because it must not bind,
    // start sessions or touch the store.
    if std::env::args().nth(1).as_deref() == Some("relay") {
        return relay(&name).await;
    }
    // `wf-daemon move <folder> <to>`: the same kind of client, asking the
    // daemon serving here to move a project — what the cleanup script runs.
    if std::env::args().nth(1).as_deref() == Some("move") {
        return move_project(&name).await;
    }
    // `wf-daemon same-wire`: does the daemon serving here speak this build's
    // wire? 0 yes, 1 no, 4 nothing answered — what `cargo rebuild` asks a
    // remote host after installing a new build there, to restart its daemon
    // (and end its sessions) only when the app could not talk to it otherwise.
    if std::env::args().nth(1).as_deref() == Some("same-wire") {
        return match wf_daemon::asking::same_wire(&name).await {
            Some(true) => ExitCode::SUCCESS,
            Some(false) => ExitCode::from(1),
            None => ExitCode::from(4),
        };
    }
    // `wf-daemon record <since>`: this machine's record of working time from
    // `since` (milliseconds) on, printed — what another machine's daemon runs
    // over ssh to keep a copy of it (M3.28). Reads files only: it never binds,
    // starts anything or asks the daemon serving here.
    if std::env::args().nth(1).as_deref() == Some("record") {
        return record();
    }
    // Moving sessions and files between machines (M3.29): `carry <verb>` at
    // each end, `outbox` for the desktop to hear what a box wants sent, `send`,
    // `secret` and `skill` for a session. None of them binds or serves.
    let words: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = wf_daemon::carry::command(&words).await {
        return code;
    }
    // `wf-daemon mcp`: tools for an agent, on stdin and stdout (M3.31). A
    // client of the daemon serving here, like the relay.
    if words.first().is_some_and(|word| word == "mcp") {
        wf_daemon::mcp::serve(name).await;
        // As the relay leaves, and for its reason.
        std::process::exit(0);
    }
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
    let state = dirs::state_file();
    let daemon = Daemon::with_store(Arc::new(Json::at(&state)));
    // Idempotent: a daemon started twice in the same place finds the project it
    // made last time rather than making a second one.
    let project = match daemon.add_project(&cwd) {
        Ok(project) => project,
        Err(e) => {
            log(format_args!("cannot serve {}: {e}", cwd.display()));
            return ExitCode::FAILURE;
        }
    };
    hook_channel(&daemon).await;

    // Asked for by name or not at all. It used to be opened on every start, as
    // something for the first screen to show before agents existed; it now sat
    // among a project's conversations as a row that was none of them. A test
    // that needs a session to type into still gets one the same way.
    if std::env::var("WORKFLOW_SHELL").is_ok_and(|s| !s.trim().is_empty()) {
        let shell = Shell::detect();
        if let Err(e) = daemon.start_session(project, &shell.name(), &shell.spawn(&cwd)) {
            // Still worth serving: the client shows the project, and why the
            // session is missing is a question for the log.
            log(format_args!("could not start {}: {e}", shell.program));
        }
    }

    log(format_args!(
        "pid {} listening on {name}, serving {} — {} project(s), kept in {}",
        std::process::id(),
        cwd.display(),
        daemon.projects().len(),
        state.display()
    ));
    // After the first session, because that is when the library is loaded and
    // therefore when the question has an answer.
    if let Some(console) = wf_daemon::console::in_use() {
        log(format_args!("{console}"));
    }
    daemon.with_conversations();
    daemon.keep_time();
    tokio::spawn(wf_daemon::timekeeping::clock(Arc::clone(&daemon)));
    tokio::spawn(wf_daemon::boxes::keep(Arc::clone(&daemon)));
    tokio::spawn(wf_daemon::carry::outbox::tend());
    tokio::spawn(reconcile::reconcile(Arc::clone(&daemon)));
    tokio::spawn(wf_daemon::conversations::watch(Arc::clone(&daemon)));
    tokio::spawn(reap::reap(Arc::clone(&daemon)));
    run(listener, daemon, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await;
    log(format_args!("stopped"));
    ExitCode::SUCCESS
}

/// Pump this machine's daemon socket to stdin and stdout until either closes.
/// Why nothing answered goes to stderr, which the app on the other end shows.
///
/// **It leaves with `process::exit`, not by returning.** tokio reads stdin with
/// a blocking read on a thread of its own that nothing can cancel, and a
/// runtime being dropped waits for it — so a relay whose daemon went away
/// would otherwise sit until its client next wrote something, and the client
/// would go on believing it was connected.
async fn relay(name: &str) -> ExitCode {
    let code = match wf_daemon::relay::relay(name, tokio::io::stdin(), tokio::io::stdout()).await {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("wf-daemon relay: {e}");
            1
        }
    };
    std::process::exit(code)
}

/// Print this machine's record of working time from the `since` given, for
/// the machine that keeps a copy of it (see `wf_daemon::diary::far`).
fn record() -> ExitCode {
    use std::io::Write;
    let since = std::env::args()
        .nth(2)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let text = wf_daemon::diary::far::export(
        &dirs::instance_dir().join("time"),
        &dirs::state_file(),
        since,
    );
    let mut out = std::io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("wf-daemon record: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Ask the daemon serving here to move a project, and say what came of it in
/// the exit code (see [`wf_daemon::asking`]) and one line.
async fn move_project(name: &str) -> ExitCode {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let [folder, to] = args.as_slice() else {
        eprintln!("usage: wf-daemon move <project folder> <where it goes>");
        return ExitCode::from(2);
    };
    let (folder, to) = (std::path::Path::new(folder), std::path::Path::new(to));
    let outcome = wf_daemon::asking::move_project(name, folder, to).await;
    match &outcome {
        Outcome::Moved => println!("moved {} to {}", folder.display(), to.display()),
        Outcome::Refused(why) | Outcome::NoDaemon(why) => eprintln!("wf-daemon move: {why}"),
        Outcome::NotAProject => {
            eprintln!("wf-daemon move: {} is not a project here", folder.display());
        }
    }
    ExitCode::from(outcome.code())
}

/// Take a loopback port for agents to report on, and start listening.
///
/// A daemon with no hook channel still works: agents launch, and their rows
/// show what a process can show. It is worth one line in the log, though,
/// because the missing dot is otherwise a mystery.
async fn hook_channel(daemon: &Arc<Daemon>) {
    match HookServer::bind().await {
        Ok((server, hooks, listener)) => {
            log(format_args!("hooks on 127.0.0.1:{}", server.port()));
            if let Some(path) = server.recording() {
                log(format_args!(
                    "keeping every hook payload in {}",
                    path.display()
                ));
            }
            daemon.with_hooks(Arc::clone(&server));
            tokio::spawn(server.run(listener));
            tokio::spawn(agents(Arc::clone(daemon), hooks));
        }
        Err(e) => log(format_args!(
            "no hook channel ({e}); agents will run but will not say what they are doing"
        )),
    }
}
