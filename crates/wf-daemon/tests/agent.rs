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
        extra_args: &[],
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
    let name = transport::address(&format!("{test}-{}", std::process::id()));
    let listener = transport::bind(&name).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let state = std::env::temp_dir().join(format!("workflow-test-{test}-{}", std::process::id()));
    daemon.with_state_dir(state.clone());

    let (server, hooks, hook_listener) = HookServer::bind().await.expect("a loopback port");
    daemon.with_hooks(Arc::clone(&server));
    tokio::spawn(server.run(hook_listener));
    tokio::spawn(agents(Arc::clone(&daemon), hooks));

    let cwd = std::env::current_dir().expect("a working directory");
    let project = daemon.add_project(&cwd);
    let session = daemon
        .start_agent_with(&quiet_shell(), project, None, "watch this row".into())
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
        };
        assert!(matches!(client.next().await, Event::Welcome { .. }));
        client.send(Request::Subscribe).await;
        client
    }

    async fn send(&mut self, req: Request) {
        codec::write(&mut self.out, &req).await.expect("a request");
    }

    async fn attach(&mut self, session: EntityId) {
        self.send(Request::Attach {
            session,
            cols: 120,
            rows: 12,
        })
        .await;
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

    async fn until_status_within(&mut self, session: EntityId, want: &str, patience: Duration) {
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
        .unwrap_or_else(|_| {
            panic!(
                "never said {want:?}; it said {seen:?}. The pane held:
{}",
                self.text()
            )
        });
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
    // state machine alone: `background_tasks` is empty, and it is the pair of
    // subagent hooks that decides.
    let at = start("agent-subagents").await;
    let mut client = Client::connect(&at.name).await;

    report(&at, "UserPromptSubmit", r#"{"prompt":"spawn some help"}"#).await;
    report(&at, "SubagentStart", r#"{"agent_id":"a1"}"#).await;
    report(&at, "SubagentStart", r#"{"agent_id":"a2"}"#).await;
    report(&at, "Stop", r#"{"background_tasks":[]}"#).await;
    report(&at, "SubagentStop", r#"{"agent_id":"a1"}"#).await;
    client.until_status(at.session, status::RUNNING).await;

    report(&at, "SubagentStop", r#"{"agent_id":"a2"}"#).await;
    client
        .until_status(at.session, status::FINISHED_UNREAD)
        .await;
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
    let refused = at.daemon.resume(at.session).expect_err("it is still alive");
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

    let next = at.daemon.resume(at.session).expect("picked up again");
    assert_ne!(next, at.session, "a row of its own, not the old one back");
    // The old row keeps its screen and stops owning the conversation, so it
    // cannot be resumed twice into two sessions of the same id.
    assert!(at.daemon.resume(at.session).is_err());
}

/// The real thing, and the only test here that costs money.
///
/// Everything above proves the chain with a shell standing in for an agent. This
/// one launches Claude Code itself, in a directory of its own, with a prompt
/// that asks for a word back — and watches the row go yellow and then green
/// without anything in the test knowing a hook from a PTY.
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
    let project = daemon.add_project(&cwd);
    let session = daemon
        .start_agent(project, None, "Reply with the single word READY.".into())
        .expect("claude launches");

    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(run(listener, Arc::clone(&daemon), async {
        let _ = stopped.await;
    }));
    let mut client = Client::connect(&name).await;
    client.attach(session).await;

    // A directory the CLI has not seen before opens with a trust prompt, and
    // nothing at all is reported until it is answered. Found by running this:
    // the row sat idle and the pane held the question. Answer it the way a
    // person would — it is the same keystrokes through the same path.
    // Generous: this is a 237MB binary starting cold under a PTY, and on a
    // machine with an antivirus in the way its first frame has taken over half
    // a minute to arrive.
    if client
        .appears("trust this folder", Duration::from_secs(120))
        .await
    {
        // Down, then Enter. **Both spellings of Down**: a full-screen TUI asks
        // for application cursor keys, and the plain `ESC [ B` then means
        // nothing to it — the first run of this test answered "No, exit" by
        // accident and the session was gone in two seconds. The app's own
        // encoder knows which spelling the child wants; a test holding raw
        // bytes does not, so it tries both and checks that the answer moved.
        for down in [&b"\x1b[B"[..], &b"\x1bOB"[..]] {
            client
                .send(Request::Input {
                    session,
                    data: down.to_vec(),
                })
                .await;
            if client.appears("❯ Yes", Duration::from_secs(3)).await {
                break;
            }
        }
        assert!(
            client.text().contains("❯ Yes"),
            "the trust prompt would not move:\n{}",
            client.text()
        );
        client
            .send(Request::Input {
                session,
                data: b"\r".to_vec(),
            })
            .await;
    }

    client
        .until_status_within(session, status::RUNNING, patience)
        .await;
    client
        .until_status_within(session, status::FINISHED_UNREAD, patience)
        .await;
    println!("the agent said: {:?}", client.text().trim_end());
    drop(stop);
}
