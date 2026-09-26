//! A supervised session, end to end: the daemon launches it, the agent reports
//! on the URL it was launched with, and a watching client sees the row change
//! colour.
//!
//! The harness here is a plain shell rather than Claude Code — it takes no
//! flags, it is certainly installed, and it does not cost anything to run. What
//! is under test is everything *around* the agent: that the settings file says
//! where to report, that the token in it is the one the listener wants, that a
//! report moves the status machine, and that the change reaches a client.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio::time::timeout;

use wf_agent::harness::Harness;
use wf_agent::hooks::HookServer;
use wf_core::codec;
use wf_core::proto::{Entity, EntityId, Event, Request};
use wf_core::screen::Grid;
use wf_core::status;
use wf_core::transport::{self, ClientStream};
use wf_core::WIRE_FINGERPRINT;
use wf_daemon::{agents, run, Daemon};

const PATIENCE: Duration = Duration::from_secs(20);

/// A harness that runs something harmless and takes no flags at all: the
/// process-level half of what a real one does, which is all this needs.
fn quiet_shell() -> Harness {
    Harness {
        id: "test",
        label: "a shell",
        program: if cfg!(windows) { "cmd" } else { "sh" },
        session_id_flag: None,
        settings_flag: None,
        name_flag: None,
        model_flag: None,
        effort_flag: None,
        permission_mode_flag: None,
        resume_flag: None,
        positional_prompt: false,
        // Nothing invented by a test ever reaches the CLI's own config.
        asks_about_new_directories: false,
        extra_args: &[],
    }
}

/// The same shell, under a harness that **does** carry a permission-mode flag.
///
/// The flag is the whole point: with it, what a launch asked for is in the
/// argv and on the row, and the two launch paths can be compared.
fn flagged_shell() -> Harness {
    Harness {
        permission_mode_flag: Some("--permission-mode"),
        resume_flag: Some("--resume"),
        ..quiet_shell()
    }
}

struct Started {
    name: String,
    /// This daemon's own, so tests running side by side cannot read each
    /// other's settings files — and pick up each other's tokens with them.
    state: std::path::PathBuf,
    daemon: Arc<Daemon>,
    session: EntityId,
    /// Where the agent was told to report, and with what.
    url: String,
    token: String,
    _stop: oneshot::Sender<()>,
}

/// A daemon with a hook channel, holding one project with one supervised
/// session in it.
async fn start(test: &str) -> Started {
    let cwd = std::env::current_dir().expect("a working directory");
    start_in(test, &cwd, quiet_shell()).await
}

/// The same, somewhere of the caller's choosing and running what it says.
async fn start_in(test: &str, cwd: &std::path::Path, harness: Harness) -> Started {
    let name = transport::address(&format!("{test}-{}", std::process::id()));
    let listener = transport::bind(&name).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let state = std::env::temp_dir().join(format!("workflow-test-{test}-{}", std::process::id()));
    daemon.with_state_dir(state.clone());

    let (server, hooks, hook_listener) = HookServer::bind().await.expect("a loopback port");
    daemon.with_hooks(Arc::clone(&server));
    tokio::spawn(server.run(hook_listener));
    tokio::spawn(agents(Arc::clone(&daemon), hooks));

    let project = daemon.add_project(cwd).expect("a project");
    let session = daemon
        .start_agent_with(&harness, project, None, "watch this row".into())
        .expect("an agent");

    let (url, token) = reported_to(&state, session);
    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(run(listener, Arc::clone(&daemon), async {
        let _ = stopped.await;
    }));
    Started {
        name,
        state,
        daemon,
        session,
        url,
        token,
        _stop: stop,
    }
}

/// What the agent was told, read back out of the file it was launched with —
/// which is exactly what Claude Code itself would read.
fn reported_to(state: &std::path::Path, session: EntityId) -> (String, String) {
    let path = state.join(format!("hooks-{}.json", session.0));
    let body = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("the settings file at {}: {e}", path.display()));
    let settings: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let hook = &settings["hooks"]["Stop"][0]["hooks"][0];
    let url = hook["url"].as_str().expect("a url").to_string();
    let token = hook["headers"]["Authorization"]
        .as_str()
        .expect("an authorization header")
        .trim_start_matches("Bearer ")
        .to_string();
    (url.split('?').next().expect("a path").to_string(), token)
}

/// Report something, the way the agent would.
async fn report(at: &Started, event: &str, body: &str) {
    let url = format!("{}?event={event}", at.url);
    let rest = url.strip_prefix("http://").expect("an http url");
    let (authority, path) = rest.split_once('/').expect("a path");
    let mut stream = TcpStream::connect(authority).await.expect("connect");
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {authority}\r\nAuthorization: Bearer {}\r\n\
         Content-Length: {}\r\n\r\n{body}",
        at.token,
        body.len()
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("read");
    assert!(answer.contains("200"), "the agent was refused: {answer}");
}

/// **The socket is read on a task of its own, and whole events come over a
/// channel.** The codec is not cancel-safe — the daemon's own client says so —
/// so a `timeout` wrapped around a read is a read abandoned halfway through a
/// frame, and every frame after it is nonsense. This cost a live run to find:
/// the screen simply stopped arriving, the test sat out its patience, and the
/// pane it printed at the end was the last thing it had understood.
struct Client {
    out: tokio::io::WriteHalf<ClientStream>,
    events: tokio::sync::mpsc::Receiver<Event>,
    grid: Grid,
    /// Whether this client ever asked for a screen.
    ///
    /// Recorded so that a failure does not print a blank pane as though it
    /// were evidence. Most tests here never attach — they watch rows, not
    /// screens — and the pane a panic used to print for those was the 1×1 grid
    /// `connect` starts with, which looks exactly like a child that drew
    /// nothing. One `ubuntu-latest` failure was read that way for an hour.
    attached: bool,
    /// How many screens have actually arrived. Asking is not being answered:
    /// until the first frame lands the grid is still that 1×1 blank, whether
    /// or not anyone attached.
    frames: usize,
}

impl Client {
    async fn connect(name: &str) -> Client {
        let stream = transport::connect(name).await.expect("connect");
        let (mut r, mut out) = tokio::io::split(stream);
        codec::write(
            &mut out,
            &Request::Hello {
                fingerprint: WIRE_FINGERPRINT,
            },
        )
        .await
        .expect("hello");

        let (tx, events) = tokio::sync::mpsc::channel::<Event>(256);
        tokio::spawn(async move {
            while let Ok(Some(event)) = codec::read::<_, Event>(&mut r).await {
                if tx.send(event).await.is_err() {
                    return;
                }
            }
        });

        let mut client = Client {
            out,
            events,
            grid: Grid::blank(1, 1),
            attached: false,
            frames: 0,
        };
        assert!(matches!(client.next().await, Event::Welcome { .. }));
        client.send(Request::Subscribe).await;
        client
    }

    async fn send(&mut self, req: Request) {
        codec::write(&mut self.out, &req).await.expect("a request");
    }

    async fn attach(&mut self, session: EntityId) {
        self.attached = true;
        self.send(Request::Attach {
            session,
            cols: 120,
            rows: 12,
        })
        .await;
    }

    /// The pane as a failure should report it: the screen if one ever arrived,
    /// and otherwise the reason there is none.
    ///
    /// **Asking for a screen is not being sent one**, which is the narrower
    /// half of the same trap: a test that attaches and then fails before the
    /// first frame lands would print the 1×1 starting grid and call it a pane.
    /// So the frames are counted, not the request.
    fn pane_or_why_not(&self) -> String {
        match (self.attached, self.frames) {
            (_, 1..) => self.text(),
            (true, 0) => "(attached, but no frame has arrived, so there is no pane — \
                          nothing here says whether the child drew anything)"
                .to_string(),
            (false, 0) => "(this client never attached, so there is no pane — nothing \
                           here says whether the child drew anything)"
                .to_string(),
        }
    }

    fn text(&self) -> String {
        self.grid
            .lines
            .iter()
            .map(|l| l.0.iter().map(|c| c.0).collect::<String>())
            .collect::<Vec<_>>()
            .join(
                "
",
            )
    }

    /// Whether `needle` turns up on the screen within `patience`.
    ///
    /// Only the live test uses this, so it is dead code in an ordinary run.
    #[allow(dead_code)]
    ///
    /// Not turning up is an answer here rather than a failure. A screen that
    /// has stopped changing sends nothing at all, so this waits on events with
    /// a deadline rather than assuming another one is coming.
    async fn appears(&mut self, needle: &str, patience: Duration) -> bool {
        timeout(patience, async {
            while !self.text().contains(needle) {
                if self.recv().await.is_none() {
                    return false;
                }
            }
            true
        })
        .await
        .unwrap_or(false)
    }

    /// The next event, or `None` once the daemon has gone. Applies screens on
    /// the way past, so the grid is always as fresh as the last thing read.
    async fn recv(&mut self) -> Option<Event> {
        let event = self.events.recv().await?;
        if let Event::Screen(frame) = &event {
            self.grid.apply(frame);
            self.frames += 1;
        }
        Some(event)
    }

    /// Read until the screen shows `needle` at least `times` times.
    async fn until_shown(&mut self, needle: &str, times: usize) {
        timeout(PATIENCE, async {
            while self.text().matches(needle).count() < times {
                self.next().await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "{needle:?} never shown {times}x:
{}",
                self.text()
            )
        });
    }

    async fn next(&mut self) -> Event {
        timeout(PATIENCE, self.recv())
            .await
            .expect("an event in time")
            .expect("the daemon is still there")
    }

    /// Wait until the session's row says `status`, and fail saying what it did
    /// say if it never does.
    async fn until_status(&mut self, session: EntityId, want: &str) {
        self.until_status_within(session, want, PATIENCE).await
    }

    /// What the row settled on: every status it was given inside `patience`,
    /// with the last one last.
    ///
    /// The difference between this and [`Client::until_status`] is the
    /// difference between "it said this at some point" and "this is what it
    /// says" — and a gate that is supposed to *hold* a status can only be
    /// tested by the second.
    async fn settled(&mut self, session: EntityId, patience: Duration) -> Vec<String> {
        let mut seen = Vec::new();
        let _ = timeout(patience, async {
            loop {
                let Some(event) = self.recv().await else {
                    std::future::pending().await
                };
                let rows = match event {
                    Event::Snapshot { entities } => entities,
                    Event::Upserted(entity) => vec![entity],
                    _ => continue,
                };
                for row in rows {
                    if let Entity::Session(s) = row {
                        if s.id == session {
                            seen.push(s.status);
                        }
                    }
                }
            }
        })
        .await;
        seen
    }

    async fn until_status_within(&mut self, session: EntityId, want: &str, patience: Duration) {
        if let Err(seen) = self.reaching(session, want, patience).await {
            panic!(
                "never said {want:?}; it said {seen:?}. The pane held:
{}",
                self.pane_or_why_not()
            )
        }
    }

    /// The same wait, with the failure handed back instead of panicked on: the
    /// statuses the row did say. For a test that has more to add about *why*
    /// than the row and the pane can say between them.
    async fn reaching(
        &mut self,
        session: EntityId,
        want: &str,
        patience: Duration,
    ) -> Result<(), Vec<String>> {
        let mut seen = Vec::new();
        timeout(patience, async {
            loop {
                // Not through `next`, whose own patience is shorter than this
                // one: a real agent can think for longer than a test usually
                // waits for anything.
                let Some(event) = self.recv().await else {
                    std::future::pending().await
                };
                let rows = match event {
                    Event::Snapshot { entities } => entities,
                    Event::Upserted(entity) => vec![entity],
                    _ => continue,
                };
                for row in rows {
                    if let Entity::Session(s) = row {
                        if s.id == session {
                            if s.status == want {
                                return;
                            }
                            seen.push(s.status);
                        }
                    }
                }
            }
        })
        .await
        .map_err(|_| seen)
    }
}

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
async fn a_prompt_lands_in_a_live_session_without_attaching_to_it() {
    // The point of the feature: say something to an agent from the list, with
    // the pane belonging to somebody else. The client here only watches.
    let at = start("agent-prompt").await;
    let mut client = Client::connect(&at.name).await;
    client.attach(at.session).await;

    at.daemon.prompt(at.session, "echo prompt-marker");
    // Once as it arrives, once as the shell prints it. If the bracketed paste
    // leaked through as text, neither happens and this says so.
    client.until_shown("prompt-marker", 2).await;
}

#[tokio::test]
async fn the_settings_file_goes_when_the_session_does() {
    // Nothing we write lives in a file Claude Code owns, and nothing we write
    // outlives the session it was written for.
    let at = start("agent-cleanup").await;
    let path = at.state.join(format!("hooks-{}.json", at.session.0));
    assert!(path.exists(), "{path:?}");

    at.daemon.prompt(at.session, "exit");
    timeout(PATIENCE, async {
        while path.exists() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} is still there", path.display()));
}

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
    timeout(PATIENCE, async {
        while at
            .daemon
            .session(at.session)
            .is_some_and(|s| s.exit().is_none())
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the child exits");

    let next = at.daemon.start_again(at.session).expect("picked up again");
    assert_ne!(next, at.session, "a row of its own, not the old one back");
    // The old row keeps its screen and stops owning the conversation, so it
    // cannot be resumed twice into two sessions of the same id.
    assert!(at.daemon.start_again(at.session).is_err());
}

/// The spawn gate: one person pressing twice, or two clients at once, must
/// produce one session. Without it both asks pass the "has it ended?" check
/// and two CLIs open on the same conversation.
#[tokio::test]
async fn two_asks_at_once_start_one_session_and_not_two() {
    let at = start("agent-race").await;
    at.daemon.prompt(at.session, "exit");
    timeout(PATIENCE, async {
        while at
            .daemon
            .session(at.session)
            .is_some_and(|s| s.exit().is_none())
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the child exits");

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

/// The real thing, and the only test here that costs money.
///
/// Everything above proves the chain with a shell standing in for an agent. This
/// one launches Claude Code itself, in a directory of its own, with a prompt
/// that asks for a word back — and watches the row go yellow and then green
/// without anything in the test knowing a hook from a PTY.
///
/// **It launches the CLI in its non-interactive mode**, and that is a deliberate
/// limit on what it proves. Interactively, a directory the CLI has not seen
/// before opens with a trust prompt that only a person can answer — four live
/// runs went into establishing that a test cannot answer it reliably, and the
/// last of them left the dialog on screen with the session alive and silent
/// behind it. So this proves the hook channel, the status machine and the wire
/// against the real CLI; what it does not prove is the interactive first
/// launch, which a person meets in the pane anyway.
///
/// Ignored by default: it needs the CLI installed and logged in, it talks to the
/// network, and it spends tokens. Run it deliberately:
/// `cargo test -p wf-daemon --test agent -- --ignored --nocapture`
#[tokio::test]
#[ignore = "launches a real agent: needs Claude Code, the network, and tokens"]
async fn a_real_agent_reports_for_itself() {
    let patience = Duration::from_secs(180);
    let name = transport::address(&format!("agent-real-{}", std::process::id()));
    let listener = transport::bind(&name).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let state = std::env::temp_dir().join(format!("workflow-real-{}", std::process::id()));
    daemon.with_state_dir(state);

    let (server, hooks, hook_listener) = HookServer::bind().await.expect("a loopback port");
    daemon.with_hooks(Arc::clone(&server));
    tokio::spawn(server.run(hook_listener));
    tokio::spawn(agents(Arc::clone(&daemon), hooks));

    // Somewhere harmless: agents here run unattended, so they are not pointed
    // at a repository by a test.
    let cwd = std::env::temp_dir().join(format!("workflow-real-work-{}", std::process::id()));
    std::fs::create_dir_all(&cwd).expect("a working directory");
    let project = daemon.add_project(&cwd).expect("a project");
    // Claude Code, as the app launches it, plus `-p`. Its own `--help` says the
    // workspace trust dialog is skipped when it is not interactive, and the
    // spike showed hooks fire in this mode exactly as they do in the other.
    let headless = Harness {
        extra_args: &["-p"],
        ..wf_agent::harness::CLAUDE_CODE
    };
    let session = daemon
        .start_agent_with(
            &headless,
            project,
            None,
            "Reply with the single word READY.".into(),
        )
        .expect("claude launches");

    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(run(listener, Arc::clone(&daemon), async {
        let _ = stopped.await;
    }));
    let mut client = Client::connect(&name).await;
    client.attach(session).await;

    // Yellow while it works, green when it finishes — from hooks the CLI sent
    // to a port it was told about in a file we wrote, through a status machine
    // that has never heard of Claude Code, onto a row over the wire.
    client
        .until_status_within(session, status::RUNNING, patience)
        .await;
    client
        .until_status_within(session, status::FINISHED_UNREAD, patience)
        .await;
    println!("the pane held:\n{}", client.text().trim_end());
    drop(stop);
}

/// A repository with one commit in it, somewhere disposable.
///
/// Spelled the way the daemon spells it. The temp directory is not always its
/// own long name — on a GitHub runner it is `C:\Users\RUNNER~1\...` — and git
/// answers in long names, so a path compared against the raw one is a sibling
/// of nothing.
fn a_repository(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("workflow-repo-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a directory");
    let dir = wf_daemon::projects::tidy(&dir).expect("a real directory");
    for args in [
        &["init", "--quiet"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "A Test"],
        &["commit", "--quiet", "--allow-empty", "-m", "root"],
    ] {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&dir)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}: {out:?}");
    }
    dir
}

/// The worktrees the daemon knows about, by id.
fn worktrees(daemon: &Arc<Daemon>) -> Vec<(EntityId, String, bool)> {
    daemon
        .subscribe()
        .0
        .into_iter()
        .filter_map(|e| match e {
            Entity::Worktree(w) => Some((w.id, w.path, w.ours)),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_task_gets_a_checkout_of_its_own_and_gives_it_back() {
    // The whole worktree half, against real git: cut a branch beside the
    // repository, run something in it, and put it away with the session still
    // alive in it — which on Windows is the case that decides whether any of
    // this works, because a live process's working directory cannot be removed.
    let repo = a_repository("cut");
    let at = start_in("agent-worktree", &repo, quiet_shell()).await;
    let project = at.daemon.subscribe().0.into_iter().find_map(|e| match e {
        Entity::Project(p) => Some(p.id),
        _ => None,
    });
    let project = project.expect("a project");

    let session = at
        .daemon
        .start_agent_with(
            &quiet_shell(),
            project,
            Some("feat/x".into()),
            "do the thing".into(),
        )
        .expect("a task with a checkout of its own");

    let cut = worktrees(&at.daemon);
    assert_eq!(cut.len(), 1, "{cut:?}");
    let (worktree, path, ours) = cut.into_iter().next().expect("the one we cut");
    assert!(ours, "we cut it, so it is ours to remove");
    let path = std::path::PathBuf::from(&path);
    assert!(path.is_dir(), "{path:?}");
    assert!(
        path.starts_with(repo.parent().expect("a parent")),
        "a sibling of the repository, not a child: {path:?}"
    );
    assert!(at.daemon.session(session).is_some(), "running in it");

    at.daemon.reclaim(worktree).expect("put away");
    assert!(!path.exists(), "the checkout is gone: {path:?}");
    assert!(worktrees(&at.daemon).is_empty(), "and so is its row");
    assert!(
        at.daemon.session(session).is_none(),
        "and the session in it"
    );

    // The branch stays, which is what the confirmation promises.
    let branches = std::process::Command::new("git")
        .args(["branch", "--list", "feat/x"])
        .current_dir(&repo)
        .output()
        .expect("git runs");
    assert!(
        String::from_utf8_lossy(&branches.stdout).contains("feat/x"),
        "the branch outlives the checkout"
    );
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn a_checkout_we_did_not_cut_is_refused() {
    let repo = a_repository("adopt");
    let at = start_in("agent-adopted", &repo, quiet_shell()).await;
    let project = at
        .daemon
        .subscribe()
        .0
        .into_iter()
        .find_map(|e| match e {
            Entity::Project(p) => Some(p.id),
            _ => None,
        })
        .expect("a project");

    // As `adopt_worktrees` records one found on disk at startup.
    let theirs = at.daemon.insert_worktree(|id| {
        Entity::Worktree(wf_core::proto::Worktree {
            id,
            project,
            name: "hand-cut".into(),
            path: repo.display().to_string(),
            ours: false,
        })
    });
    let refused = at.daemon.reclaim(theirs).expect_err("not ours");
    assert!(refused.to_string().contains("not ours"), "{refused}");
    assert!(repo.is_dir(), "and nothing was touched");
    let _ = std::fs::remove_dir_all(&repo);
}

/// A harness that says it is busy in the one way that survives a cancelled
/// turn, and then waits around long enough to be seen saying it.
fn busy_shell() -> Harness {
    Harness {
        program: if cfg!(windows) { "powershell" } else { "sh" },
        extra_args: if cfg!(windows) {
            &[
                "-NoProfile",
                "-Command",
                "Write-Host -NoNewline ([char]27 + ']9;4;1;0' + [char]7); Write-Host 'busy'; \
                 Start-Sleep -Seconds 10",
            ]
        } else {
            &[
                "-c",
                "printf '\x1b]9;4;1;0\x07'; printf 'busy\\n'; sleep 10",
            ]
        },
        ..quiet_shell()
    }
}

/// The word the busy shell prints after its escape, and why it prints one.
///
/// An `OSC 9;4` draws nothing, so a session that received it looks exactly
/// like one that received nothing at all. With a visible word behind it the
/// two come apart: a blank pane means no byte of the child's output ever
/// reached the emulator, and `busy` on the pane means the child's output did
/// reach it.
///
/// **It holds by ordering, not by arriving together.** The shell writes the
/// escape and the word as two writes, and the reader may well see them as two
/// chunks; what makes the word evidence is that it was written *after* the
/// escape, through the same pipe, into the same parser. The parser is
/// stateful and `Screen::progress` latches what it finds, so an escape split
/// across chunks is scanned exactly as one that is not. The word on the pane
/// means the escape went in ahead of it.
const BUSY: &str = "busy";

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
            let pane = pane(live);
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
        "never said {:?}; it said {seen:?}.
{told}
And {machine}.",
        status::RUNNING
    );
}

/// **Nothing reports a cancelled turn.** (T18, from T11. Run 2026-09-24.)
///
/// T11 disproved half of M4.5's premise: Claude Code sends no `OSC 9;4`, so the
/// emulator route to cancel detection is empty. The other half — that no hook
/// fires when a person presses Esc — was inherited from nebula and had never
/// been tested here. It holds. A turn forty numbers deep, interrupted, with the
/// pane showing `Interrupted - What should Claude do instead?`, produced **no
/// hook at all** in the forty-five seconds after. So both routes are empty and
/// T18 is a real decision rather than a missing line of code.
///
/// This stays as a test rather than a note because the day it starts failing is
/// the day T18 answers itself for free.
///
/// It launches the CLI **interactively**, which the other live test cannot: a
/// directory the CLI has not seen before opens with a trust prompt only a
/// person can answer. So it runs in this repository, which is already trusted
/// on a machine that has used the CLI here — and that is a real limit on where
/// this test can run at all.
///
/// The prompt asks for something long and toolless, the Esc goes in while it is
/// still going, and every hook that arrives is printed with the moment it
/// arrived. `agents` is deliberately not running: the events are read raw
/// rather than after the status machine has had its way with them.
///
/// It launches exactly the way the app does. The first run of it could not:
/// the app launched with `bypassPermissions` then, and the CLI answers that
/// with a full-screen warning that blocks everything until a person accepts
/// it — which is how T3 was found. Agents are launched with `acceptEdits` now,
/// so there is no warning to get past and nothing here has to work around one.
///
/// Ignored by default: it needs the CLI installed and logged in, it talks to
/// the network, and it spends tokens. Run it deliberately:
/// `cargo test -p wf-daemon --test agent -- --ignored --nocapture cancelled`
#[tokio::test]
#[ignore = "launches a real agent interactively: needs Claude Code, the network, and tokens"]
async fn what_a_cancelled_turn_reports() {
    let working = Duration::from_secs(60);
    let after_escape = Duration::from_secs(45);

    let daemon: Arc<Daemon> = Daemon::new();
    let state = std::env::temp_dir().join(format!("workflow-cancel-{}", std::process::id()));
    daemon.with_state_dir(state);
    let (server, mut hooks, hook_listener) = HookServer::bind().await.expect("a loopback port");
    daemon.with_hooks(Arc::clone(&server));
    tokio::spawn(server.run(hook_listener));

    // This repository: the one directory on this machine the CLI is certain to
    // trust, which is what makes an interactive launch possible at all.
    let cwd = std::env::current_dir()
        .expect("a working directory")
        .parent()
        .expect("crates/")
        .parent()
        .expect("the repository")
        .to_path_buf();
    let project = daemon.add_project(&cwd).expect("a project");
    let session = daemon
        .start_agent_with(
            &wf_agent::harness::CLAUDE_CODE,
            project,
            None,
            "Count slowly from 1 to 200, one number per line, with a sentence \
             of your own between each. Use no tools."
                .into(),
        )
        .expect("claude launches");

    let started = std::time::Instant::now();
    let mut seen: Vec<(Duration, String)> = Vec::new();

    // Wait for the turn to be under way, then interrupt it.
    let first = timeout(working, hooks.recv()).await;
    if let Ok(Some((_, event))) = first {
        seen.push((started.elapsed(), format!("{event:?}")));
    }
    tokio::time::sleep(Duration::from_secs(12)).await;
    let live = daemon.session(session).expect("the session");
    println!("--- the pane, just before Esc ---\n{}", pane(&live));
    live.write(b"\x1b");
    let escaped = started.elapsed();
    println!("--- Esc written at {escaped:?} ---");

    // Everything that arrives afterwards, for long enough that a slow report
    // would still be caught.
    let deadline = tokio::time::Instant::now() + after_escape;
    loop {
        match timeout(Duration::from_millis(500), hooks.recv()).await {
            Ok(Some((_, event))) => seen.push((started.elapsed(), format!("{event:?}"))),
            Ok(None) => break,
            Err(_) if tokio::time::Instant::now() >= deadline => break,
            Err(_) => {}
        }
    }

    println!("--- the pane, after Esc ---\n{}", pane(&live));
    println!("--- every hook, and when ---");
    for (at, event) in &seen {
        let mark = if *at > escaped { "after " } else { "before" };
        println!("  {mark} {:>6}ms  {event}", at.as_millis());
    }
    let after: Vec<&String> = seen
        .iter()
        .filter(|(at, _)| *at > escaped)
        .map(|(_, event)| event)
        .collect();
    println!("--- {} hook(s) after Esc: {after:?} ---", after.len());

    // The turn really was running, or this measures nothing.
    assert!(
        seen.iter().any(|(_, event)| event.starts_with("Prompt")),
        "the turn never started, so the Esc cancelled nothing"
    );
    assert!(
        after.is_empty(),
        "something now reports a cancelled turn: {after:?}. That is good news          — T18 may be answerable with this instead of a timeout or a scrape.          Read what arrived and update the status machine."
    );
}

/// A session's screen as text, trailing blank lines dropped.
fn pane(session: &wf_daemon::session::Session) -> String {
    let grid = session.grid();
    let mut lines: Vec<String> = grid
        .lines
        .iter()
        .map(|line| {
            line.0
                .iter()
                .filter(|cell| cell.1 != 0)
                .map(|cell| cell.0)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect();
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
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

/// What a row says it was launched with, read the way a client reads it.
fn freedoms(daemon: &Arc<Daemon>, session: EntityId) -> Option<String> {
    let (entities, _) = daemon.subscribe();
    entities.iter().find_map(|e| match e {
        Entity::Session(row) if row.id == session => row.permission_mode.clone(),
        _ => None,
    })
}

/// Wait until `session` has ended, however it ended.
async fn until_gone(daemon: &Arc<Daemon>, session: EntityId) {
    timeout(PATIENCE, async {
        while daemon.session(session).is_some_and(|s| s.exit().is_none()) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the child exits");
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
