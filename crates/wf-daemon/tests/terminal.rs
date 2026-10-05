//! What the child sees of the terminal it was given (L1 M1.1).
//!
//! The milestone's substance — spawning under a PTY — has worked since the
//! daemon had sessions at all. What it asked for and never got is these two
//! answers, and both of them are the child's to give, so both are read off a
//! real child running under a real pseudoconsole: [`wf-probe`], built by this
//! package so the test can find it.
//!
//! **A resize reaches the child.** There is no `SIGWINCH` on Windows; a resize
//! is `ResizePseudoConsole` and the child learns by asking the console API.
//! Nothing here ever checked that it does. The probe prints its size every time
//! it changes, so the test watches the new size arrive rather than assuming the
//! call that was made had an effect.
//!
//! **The cursor query is answered on purpose.** ConPTY asks where the cursor is
//! at startup and the child is blocked until something answers (L1 D0); the
//! daemon's screen answers it next to the PTY, attached or not. That the
//! answer is *produced* is tested in `wf-screen`; that it is *written back* is
//! tested here, by a child that asks and prints what came. Without this the
//! failure is a session that never produces a byte, and nothing would say why.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use wf_core::proto::EntityId;
use wf_daemon::session::{Session, Spawn};

const PATIENCE: Duration = Duration::from_secs(20);

/// The probe, asked one of its questions, in a directory that certainly exists.
fn probe(question: &str) -> Spawn {
    Spawn {
        program: PathBuf::from(env!("CARGO_BIN_EXE_wf-probe")),
        args: vec![question.to_string()],
        cwd: std::env::temp_dir(),
        env: Vec::new(),
        env_remove: Vec::new(),
    }
}

fn start(what: Spawn, size: (u16, u16)) -> Arc<Session> {
    Session::spawn(EntityId(1), &what, size, |_| {}).expect("the probe starts")
}

/// The whole screen as text, which is where everything the probe says arrives.
fn text(session: &Session) -> String {
    session
        .grid()
        .lines
        .iter()
        .map(|line| line.0.iter().map(|cell| cell.0).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Wait for the screen to say something, or fail saying what it said instead.
fn until(session: &Session, wanted: &str) {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if text(session).contains(wanted) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("never saw {wanted:?}. The screen says:\n{}", text(session));
}

#[test]
fn a_resize_reaches_the_child() {
    let session = start(probe("size"), (80, 24));
    // It starts at the size it was spawned at — so a test that passes because
    // the child was always 100 columns wide is ruled out before the resize.
    until(&session, "size 80x24");

    session.resize(100, 30);
    until(&session, "size 100x30");

    // And again, smaller, because growing a pseudoconsole and shrinking one are
    // not the same call underneath.
    session.resize(60, 15);
    until(&session, "size 60x15");
}

#[test]
fn the_startup_cursor_query_is_answered() {
    let session = start(probe("cursor"), (80, 24));
    until(&session, "cursor ");
    let said = text(&session);
    assert!(
        !said.contains("cursor none"),
        "the child asked where the cursor was and nothing answered:\n{said}"
    );
    // The answer is a cursor position report — and the position is the one the
    // screen actually holds, which is what makes it an answer rather than a
    // canned reply.
    assert!(
        said.contains("cursor <ESC>[1;1R"),
        "expected a cursor report for the top-left corner:\n{said}"
    );
}
