//! A daemon, a hook channel and a real child, started for one test and **ended
//! when that test ends** — whatever ends it.
//!
//! Every test about a supervised session wants the same thing standing up: a
//! daemon with somewhere of its own to write, a hook server on a loopback port,
//! a project, one agent launched under it, and a client watching the rows. This
//! is that, once.
//!
//! The harness is a plain shell rather than Claude Code — it takes no flags, it
//! is certainly installed, and it does not cost anything to run. What is under
//! test is everything *around* the agent: that the settings file says where to
//! report, that the token in it is the one the listener wants, that a report
//! moves the status machine, and that the change reaches a client.
//!
//! # Why [`Started`] has a destructor (T27)
//!
//! Until 2026-09-30 nothing here called [`Daemon::shutdown`]. Cleanup rode on
//! the runtime being dropped, and that is not cleanup: a `#[tokio::test]` tears
//! its runtime down the moment the test body returns, so the `run` task that
//! would have shut the daemon down is never polled again. Every test left its
//! daemon's children and — on Windows — the console host behind each
//! pseudoconsole for the rest of the process. Measured on this machine before
//! the fix: nought to eight console hosts still running a second and a half
//! after the test binary had exited.
//!
//! That is not only untidiness. **It is load**, and load is what this file's
//! tests are bad at: fifteen daemons, fifteen children and fifteen console
//! hosts all alive at once is what lost the registration race on 2026-09-25,
//! and it is why "it passed locally" is worth nothing here. Ending each one as
//! its test finishes bounds what is alive at once by the thread count rather
//! than by the test count.
//!
//! So the teardown is a `Drop`, the way T23's launch test does it: a path out
//! that an assertion can take without asking. A panic unwinds through it, an
//! early `return` passes through it, and the tidy ending is the same code.

#![allow(dead_code)] // each test binary uses a different slice of this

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
use wf_core::transport::{self, ClientStream};
use wf_core::WIRE_FINGERPRINT;
use wf_daemon::{agents, run, Daemon};

pub const PATIENCE: Duration = Duration::from_secs(20);

/// A harness that runs something harmless and takes no flags at all: the
/// process-level half of what a real one does, which is all this needs.
pub fn quiet_shell() -> Harness {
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
        agent_flag: None,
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
pub fn flagged_shell() -> Harness {
    Harness {
        permission_mode_flag: Some("--permission-mode"),
        resume_flag: Some("--resume"),
        agent_flag: None,
        ..quiet_shell()
    }
}

/// A harness that says it is busy in the one way that survives a cancelled
/// turn, and then waits around long enough to be seen saying it.
pub fn busy_shell() -> Harness {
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
pub const BUSY: &str = "busy";

pub struct Started {
    pub name: String,
    /// This daemon's own, so tests running side by side cannot read each
    /// other's settings files — and pick up each other's tokens with them.
    pub state: std::path::PathBuf,
    pub daemon: Arc<Daemon>,
    pub session: EntityId,
    /// Where the agent was told to report, and with what.
    pub url: String,
    pub token: String,
    /// Dropped first by [`Started::drop`], so the serving loop is asked to
    /// stop before it is shut down from underneath.
    stop: Option<oneshot::Sender<()>>,
}

impl Drop for Started {
    /// End the daemon, its sessions and its children — here, synchronously,
    /// rather than by letting go of something and hoping.
    ///
    /// **The asking is not enough on its own**, which is the trap this replaces.
    /// Dropping `stop` is what [`wf_daemon::run`] waits on, and `run` is a
    /// spawned task: a `#[tokio::test]` stops polling its tasks the instant the
    /// body returns, so the shutdown at the end of `run` would never happen. So
    /// both — the ask, in case anything is still listening, and then the same
    /// work done on this thread.
    ///
    /// [`Daemon::shutdown`] blocks for up to the grace per session, which is
    /// the point: it waits for the children to be gone and the pseudoconsoles
    /// closed. Blocking the runtime here costs nothing — the test is over.
    fn drop(&mut self) {
        drop(self.stop.take());
        end_daemon(&self.daemon, &self.state);
    }
}

/// The same promise for a daemon a test built by hand rather than through
/// [`start`] — which is what the two live tests do, because they need the
/// pieces in a different order. They spend tokens and launch the real CLI, so
/// they are the last tests that should leak one.
pub struct Ending {
    pub daemon: Arc<Daemon>,
    pub state: std::path::PathBuf,
}

impl Drop for Ending {
    fn drop(&mut self) {
        end_daemon(&self.daemon, &self.state);
    }
}

/// End a daemon, its sessions and its children, and take its scratch directory
/// with them. Blocking, by design: it waits for the children to be gone and
/// the pseudoconsoles closed.
fn end_daemon(daemon: &Arc<Daemon>, state: &std::path::Path) {
    daemon.shutdown();
    // The settings files are already gone — `shutdown` retires every agent —
    // but the directory they were in is ours and is named after this test, so
    // nothing else will ever clear it.
    let _ = std::fs::remove_dir_all(state);
}

/// Shorten the grace every stop waits out, once per test binary.
///
/// **Ending each daemon costs time, and this is what stops that time being
/// the new worst thing in CI.** The stand-in here is `cmd` or `sh` sitting at
/// a prompt: it ignores the interrupt, so every teardown walks the whole
/// escalation and pays the full grace, three seconds at a time. Nothing in
/// these files is about the escalation — `tests/contain.rs` is, and it
/// shortens the grace for the same reason — so the politeness is bought down
/// to something a test can afford.
///
/// **Not for the live tests.** They launch Claude Code, which does answer an
/// interrupt, and a real agent being shut down deserves the real grace; they
/// build their daemons by hand and never come through here.
///
/// Once, and before the first session exists, because the value is read by
/// every stop on every thread.
fn hurry() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| std::env::set_var("WORKFLOW_GRACE_MS", "400"));
}

/// A daemon with a hook channel, holding one project with one supervised
/// session in it.
pub async fn start(test: &str) -> Started {
    let cwd = std::env::current_dir().expect("a working directory");
    start_in(test, &cwd, quiet_shell()).await
}

/// The same, somewhere of the caller's choosing and running what it says.
pub async fn start_in(test: &str, cwd: &std::path::Path, harness: Harness) -> Started {
    hurry();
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

    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(run(listener, Arc::clone(&daemon), async {
        let _ = stopped.await;
    }));
    // Built before the settings file is read, so that a test whose agent
    // launched but whose file is unreadable still ends the daemon it started.
    let mut at = Started {
        name,
        state,
        daemon,
        session,
        url: String::new(),
        token: String::new(),
        stop: Some(stop),
    };
    let (url, token) = reported_to(&at.state, session);
    at.url = url;
    at.token = token;
    at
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
pub async fn report(at: &Started, event: &str, body: &str) {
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
pub struct Client {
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
    pub async fn connect(name: &str) -> Client {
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

    pub async fn send(&mut self, req: Request) {
        codec::write(&mut self.out, &req).await.expect("a request");
    }

    pub async fn attach(&mut self, session: EntityId) {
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

    pub fn text(&self) -> String {
        self.grid
            .lines
            .iter()
            .map(|l| l.0.iter().map(|c| c.0).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Whether `needle` turns up on the screen within `patience`.
    ///
    /// Not turning up is an answer here rather than a failure. A screen that
    /// has stopped changing sends nothing at all, so this waits on events with
    /// a deadline rather than assuming another one is coming.
    pub async fn appears(&mut self, needle: &str, patience: Duration) -> bool {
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
    pub async fn until_shown(&mut self, needle: &str, times: usize) {
        timeout(PATIENCE, async {
            while self.text().matches(needle).count() < times {
                self.next().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{needle:?} never shown {times}x:\n{}", self.text()));
    }

    pub async fn next(&mut self) -> Event {
        timeout(PATIENCE, self.recv())
            .await
            .expect("an event in time")
            .expect("the daemon is still there")
    }

    /// Wait until the session's row says `status`, and fail saying what it did
    /// say if it never does.
    pub async fn until_status(&mut self, session: EntityId, want: &str) {
        self.until_status_within(session, want, PATIENCE).await
    }

    /// What the row settled on: every status it was given inside `patience`,
    /// with the last one last.
    ///
    /// The difference between this and [`Client::until_status`] is the
    /// difference between "it said this at some point" and "this is what it
    /// says" — and a gate that is supposed to *hold* a status can only be
    /// tested by the second.
    pub async fn settled(&mut self, session: EntityId, patience: Duration) -> Vec<String> {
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

    pub async fn until_status_within(&mut self, session: EntityId, want: &str, patience: Duration) {
        if let Err(seen) = self.reaching(session, want, patience).await {
            panic!(
                "never said {want:?}; it said {seen:?}. The pane held:\n{}",
                self.pane_or_why_not()
            )
        }
    }

    /// The same wait, with the failure handed back instead of panicked on: the
    /// statuses the row did say. For a test that has more to add about *why*
    /// than the row and the pane can say between them.
    pub async fn reaching(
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

/// A repository with one commit in it, somewhere disposable.
///
/// Spelled the way the daemon spells it. The temp directory is not always its
/// own long name — on a GitHub runner it is `C:\Users\RUNNER~1\...` — and git
/// answers in long names, so a path compared against the raw one is a sibling
/// of nothing.
pub fn a_repository(test: &str) -> std::path::PathBuf {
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
pub fn worktrees(daemon: &Arc<Daemon>) -> Vec<(EntityId, String, bool)> {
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

/// The one project a [`Started`] daemon was given.
pub fn the_project(daemon: &Arc<Daemon>) -> EntityId {
    daemon
        .subscribe()
        .0
        .into_iter()
        .find_map(|e| match e {
            Entity::Project(p) => Some(p.id),
            _ => None,
        })
        .expect("a project")
}

/// A session's screen as text, trailing blank lines dropped.
pub fn pane(session: &wf_daemon::session::Session) -> String {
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

/// What a row says it was launched with, read the way a client reads it.
pub fn freedoms(daemon: &Arc<Daemon>, session: EntityId) -> Option<String> {
    let (entities, _) = daemon.subscribe();
    entities.iter().find_map(|e| match e {
        Entity::Session(row) if row.id == session => row.permission_mode.clone(),
        _ => None,
    })
}

/// Wait until `session` has ended, however it ended.
pub async fn until_gone(daemon: &Arc<Daemon>, session: EntityId) {
    timeout(PATIENCE, async {
        while daemon.session(session).is_some_and(|s| s.exit().is_none()) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the child exits");
}
