//! **Hearing from a supervised session**, end to end: the agent reports on the
//! URL it was launched with, and a watching client sees the row change colour.
//!
//! One question per file, so a red name in CI says what broke. This one is the
//! whole of `agent/reporting.rs` driven from outside: a hook posted to the
//! listener, a progress byte scanned out of a real child's screen, a client
//! reading a row, the child exiting, and the timer. Everything that *moves a
//! row* is here; everything done *to* a session is in `agent_tending.rs`, and
//! starting one again is in `agent_restart.rs`.

mod harness;

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use wf_core::status;

use harness::{busy_shell, report, start, start_in, Client, BUSY};

#[tokio::test]
async fn a_row_goes_yellow_while_it_works_and_green_when_it_finishes() {
    let at = start("agent-status").await;
    let mut client = Client::connect(&at.name).await;

    report(&at, "UserPromptSubmit", r#"{"prompt":"watch this row"}"#).await;
    client.until_status(at.session, status::RUNNING).await;

    report(
        &at,
        "Stop",
        r#"{"last_assistant_message":"all done","background_tasks":[]}"#,
    )
    .await;
    client
        .until_status(at.session, status::FINISHED_UNREAD)
        .await;
}

#[tokio::test]
async fn a_turn_with_subagents_out_does_not_go_green_until_they_are_back() {
    // The spike's finding, as a test of the whole chain rather than of the
    // state machine alone: `background_tasks` is empty on `Stop`, and it is the
    // pair of subagent hooks that decides.
    let at = start("agent-subagents").await;
    let mut client = Client::connect(&at.name).await;

    report(&at, "UserPromptSubmit", r#"{"prompt":"spawn some help"}"#).await;
    report(&at, "SubagentStart", r#"{"agent_id":"a1"}"#).await;
    report(&at, "SubagentStart", r#"{"agent_id":"a2"}"#).await;
    report(&at, "Stop", r#"{"background_tasks":[]}"#).await;
    report(&at, "SubagentStop", r#"{"agent_id":"a1"}"#).await;

    // **What it settled on, not what it once said.** Asking whether "running"
    // was ever seen would pass with the gate removed entirely: the prompt at
    // the top says that much on its own.
    let seen = client.settled(at.session, Duration::from_millis(400)).await;
    assert_eq!(
        seen.last().map(String::as_str),
        Some(status::RUNNING),
        "one subagent is still out: {seen:?}"
    );
    assert!(
        !seen.iter().any(|s| s == status::FINISHED_UNREAD),
        "it went green with a subagent still working: {seen:?}"
    );

    report(&at, "SubagentStop", r#"{"agent_id":"a2"}"#).await;
    client
        .until_status(at.session, status::FINISHED_UNREAD)
        .await;
}

#[tokio::test]
async fn reading_a_session_that_has_since_died_does_not_make_it_green_again() {
    // Every status change has to go through the machine, and the machine has to
    // know the process is gone — otherwise attaching to read the last screen of
    // a session that finished and then exited repaints the row "done, seen".
    let at = start("agent-dead").await;
    let mut client = Client::connect(&at.name).await;

    report(&at, "UserPromptSubmit", r#"{"prompt":"do it"}"#).await;
    report(&at, "Stop", r#"{"last_assistant_message":"done"}"#).await;
    client
        .until_status(at.session, status::FINISHED_UNREAD)
        .await;

    at.daemon.prompt(at.session, "exit");
    client.until_status(at.session, status::TERMINATED).await;

    client.attach(at.session).await;
    let seen = client.settled(at.session, Duration::from_millis(400)).await;
    assert!(
        seen.iter().all(|s| s == status::TERMINATED),
        "a dead row moved: {seen:?}"
    );
}

#[tokio::test]
async fn a_question_turns_the_row_red() {
    let at = start("agent-asking").await;
    let mut client = Client::connect(&at.name).await;

    report(&at, "UserPromptSubmit", r#"{"prompt":"ask me something"}"#).await;
    report(&at, "PermissionRequest", "{}").await;
    client
        .until_status(at.session, status::NEEDS_FEEDBACK)
        .await;
}

#[tokio::test]
async fn a_report_without_the_token_changes_nothing() {
    let at = start("agent-untrusted").await;
    let mut client = Client::connect(&at.name).await;

    // Another local process, guessing. It can reach the port; that is the
    // point of the token.
    let url = format!("{}?event=UserPromptSubmit", at.url);
    let rest = url.strip_prefix("http://").expect("an http url");
    let (authority, path) = rest.split_once('/').expect("a path");
    let mut stream = TcpStream::connect(authority).await.expect("connect");
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer guess\r\n\
         Content-Length: 2\r\n\r\n{{}}"
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("read");
    assert!(answer.contains("401"), "{answer}");

    // And the row is still what it was. Proved by asking for the one thing a
    // refused report would have changed it to, and timing out instead.
    let heard = timeout(
        Duration::from_millis(500),
        client.until_status(at.session, status::RUNNING),
    )
    .await;
    assert!(heard.is_err(), "a refused report moved the row anyway");
}

#[tokio::test]
async fn the_progress_signal_reaches_the_row() {
    // The delivery path for cancel detection, which the scanner and the status
    // machine are each tested for separately: bytes out of a real PTY, through
    // the emulator, into a typed event, onto the row. No hook is involved —
    // this harness does not have one — so the row moving at all is the signal
    // arriving.
    //
    // **What a failure has to say, because one said none of it.** The row and
    // the client's pane between them cannot tell a child that never ran from
    // one that ran and was not heard — and on 2026-09-25 a `ubuntu-latest`
    // failure said `["fresh", "terminated"]` over an empty pane, which is what
    // both look like. So the diagnosis is assembled here from the daemon's own
    // side of the session: the pane it actually holds, what the child exited
    // with, and how long since it last said anything.
    //
    // **And what the machine says against what the row says**, because the
    // four ways this can fail past the emulator read identically from out
    // here: the scanner not latching, the event never raised, `progress`
    // finding no agent, and the machine refusing what it was told. `None`
    // separates the third from the rest outright; a machine that says
    // `running` over a row that never did separates the fourth. What is left
    // is the first two, and the daemon's log now names which (see
    // `Daemon::progress`).
    let at = start_in("agent-progress", &std::env::temp_dir(), busy_shell()).await;
    let mut client = Client::connect(&at.name).await;
    let Err(seen) = client
        .reaching(at.session, status::RUNNING, Duration::from_secs(30))
        .await
    else {
        return;
    };
    let session = at.daemon.session(at.session);
    let told = match &session {
        Some(live) => {
            let pane = harness::pane(live);
            let said = if pane.trim().is_empty() {
                format!(
                    "nothing at all — the pane is blank, so no byte of its output \
                     reached the emulator (it would say {BUSY:?} if any had)"
                )
            } else {
                format!("this, so its output did reach the emulator:\n{pane}")
            };
            format!(
                "the child exited with {:?} and last spoke {:?} ago; it said {said}",
                live.exit(),
                live.silent_for(),
            )
        }
        None => "the daemon has no session by that id at all".to_string(),
    };
    let machine = match at.daemon.supervised_status(at.session) {
        None => "nothing supervises that row, so a progress signal had nowhere to go".to_string(),
        Some(status) if Some(status) == seen.last().map(String::as_str) => {
            format!("its machine also says {status:?}, so it was never told anything else")
        }
        Some(status) => format!(
            "its machine says {status:?} while the row says {:?}, so the machine moved \
             and the change did not arrive",
            seen.last().map(String::as_str)
        ),
    };
    panic!(
        "never said {:?}; it said {seen:?}.\n{told}\nAnd {machine}.",
        status::RUNNING
    );
}

#[tokio::test]
async fn a_session_that_stops_saying_anything_stops_claiming_to_work() {
    // **The wiring for T18**, which the status machine is tested for on its own
    // and which would otherwise be the exact kind of feature that quietly does
    // nothing: the machine has no clock and no screen, so if the daemon ever
    // stopped measuring the silence, every rule in `status.rs` would still pass
    // and no row would ever move.
    //
    // A shell sitting at its prompt is a session that has said all it is going
    // to. The prompt hook puts the row where a cancelled turn's would be —
    // yellow, with nothing coming — and the tick is what notices.
    let at = start("agent-silence").await;
    at.daemon.with_silence(Duration::ZERO);
    let mut client = Client::connect(&at.name).await;

    report(&at, "UserPromptSubmit", r#"{"prompt":"say nothing"}"#).await;
    client.until_status(at.session, status::RUNNING).await;

    at.daemon.tick();
    client
        .until_status_within(at.session, status::STALLED, Duration::from_secs(10))
        .await;

    // And it is a guess, so anything the agent says takes it back.
    report(&at, "PreToolUse", r#"{"tool_name":"Read"}"#).await;
    client.until_status(at.session, status::RUNNING).await;
}
