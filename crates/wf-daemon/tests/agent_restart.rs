//! **Starting a supervised session again**: what may be picked up, what may
//! not, what happens when two people ask at once, and what the second launch
//! asks the CLI for.
//!
//! One question per file, so a red name in CI says what broke. This is
//! `crate::restart` driven from outside. Hearing from a session is
//! `agent_reporting.rs`; what is done to a live one is `agent_tending.rs`.

mod harness;

use harness::{flagged_shell, freedoms, start, start_in, until_gone};

#[tokio::test]
async fn a_session_that_is_still_running_cannot_be_picked_up_again() {
    let at = start("agent-resume-live").await;
    let refused = at
        .daemon
        .start_again(at.session)
        .expect_err("it is still alive");
    assert!(refused.to_string().contains("still running"), "{refused}");
}

#[tokio::test]
async fn a_finished_session_carries_on_in_a_session_of_its_own() {
    let at = start("agent-resume").await;
    at.daemon.prompt(at.session, "exit");
    until_gone(&at.daemon, at.session).await;

    let next = at.daemon.start_again(at.session).expect("picked up again");
    assert_ne!(next, at.session, "a row of its own, not the old one back");
    // The old row keeps its screen and stops owning the conversation, so it
    // cannot be resumed twice into two sessions of the same id.
    assert!(at.daemon.start_again(at.session).is_err());
}

/// The row left behind has no conversation of its own any more, and until
/// 2027-01-01 that made archiving it an error: a row nothing could clear.
#[tokio::test]
async fn the_row_left_behind_can_be_archived_and_the_new_one_stays() {
    let at = start("agent-resume-archive").await;
    at.daemon.prompt(at.session, "exit");
    until_gone(&at.daemon, at.session).await;
    let next = at.daemon.start_again(at.session).expect("picked up again");

    at.daemon.archive(at.session).expect("cleared");
    assert!(at.daemon.session(at.session).is_none());
    // Its row is gone, so a second ask has nothing to find.
    let again = at.daemon.archive(at.session).expect_err("already gone");
    assert!(
        again.to_string().contains("no longer in the list"),
        "{again}"
    );

    let newer = at.daemon.session(next).expect("the new one is untouched");
    assert!(newer.exit().is_none(), "and still running");
}

/// The spawn gate: one person pressing twice, or two clients at once, must
/// produce one session. Without it both asks pass the "has it ended?" check
/// and two CLIs open on the same conversation.
#[tokio::test]
async fn two_asks_at_once_start_one_session_and_not_two() {
    let at = start("agent-race").await;
    at.daemon.prompt(at.session, "exit");
    until_gone(&at.daemon, at.session).await;

    let session = at.session;
    let (first, second) = std::thread::scope(|threads| {
        let one = threads.spawn(|| at.daemon.start_again(session));
        let two = threads.spawn(|| at.daemon.start_again(session));
        (one.join().expect("a thread"), two.join().expect("a thread"))
    });
    assert!(
        first.is_ok() != second.is_ok(),
        "exactly one of them starts it: {first:?} / {second:?}"
    );
}

/// **Picking a task up again asks for exactly what starting it asks for.**
///
/// Until 2026-09-25 it did not: starting asked for `acceptEdits` and resuming
/// asked for `bypassPermissions`, which the CLI answers with a full-screen
/// disclaimer that nothing in this app can accept — so a resumed session
/// stopped dead on a modal nobody could see. The two launch paths are two
/// functions and will stay two functions; this is what says they still agree.
///
/// **It compares the two that exist.** A third launch path would not be
/// noticed here, and the thing that would catch it is upstream: both of these
/// get their freedoms from `Plan::default()`, so a new path has to go out of
/// its way to ask for something else. What this test proves is that neither of
/// these two has gone out of its way.
///
/// What it does not pin is the *value*; that is `wf-agent`'s
/// `the_app_never_launches_with_the_mode_nothing_can_answer`, and without it
/// this test is green whatever `LAUNCH_MODE` is set to.
#[tokio::test]
async fn picking_a_session_up_again_asks_for_the_same_freedoms() {
    let at = start_in("agent-freedoms", &std::env::temp_dir(), flagged_shell()).await;
    let started = freedoms(&at.daemon, at.session).expect("a launch that said so");
    assert_eq!(started, wf_agent::harness::LAUNCH_MODE);

    at.daemon.prompt(at.session, "exit");
    until_gone(&at.daemon, at.session).await;

    let next = at.daemon.start_again(at.session).expect("picked up again");
    let resumed = freedoms(&at.daemon, next).expect("a launch that said so");
    assert_eq!(
        started, resumed,
        "starting a task and picking one up again must ask for the same \
         freedoms; two functions spell that launch, and this is what notices \
         when they drift"
    );
}
