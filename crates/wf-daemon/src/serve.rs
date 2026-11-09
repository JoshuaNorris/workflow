//! One client connection.
//!
//! Three tasks, each with one job, because the codec is not cancel-safe and a
//! frame must never be half-written: a reader that turns the socket into
//! requests, a lone writer that turns events into frames — screen frames and
//! tree changes never interleave mid-frame (nebula's `server.rs` shape) — and
//! this loop in between. A fourth, per attach, sends the screen as it changes.

use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{broadcast, mpsc};
use tokio::task::{JoinHandle, JoinSet};

use wf_core::codec;
use wf_core::proto::{EntityId, Event, Request};
use wf_core::screen::Grid;
use wf_core::WIRE_FINGERPRINT;

use crate::daemon::Daemon;
use crate::session::{Session, Watching};

mod answer;
use answer::{add_project, answer, report_time, trouble};

/// The shortest gap between two screen frames to one client. A child printing
/// flat out would otherwise be one frame per read; with the gap, everything
/// that arrived meanwhile is one frame. About the client's own frame budget.
pub const FRAME_GAP: Duration = Duration::from_millis(8);

pub async fn serve<S>(stream: S, daemon: Arc<Daemon>)
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut r, mut w) = tokio::io::split(stream);
    // Owned here, so a connection cancelled from outside — the daemon
    // stopping — takes its reader and writer with it, and the socket closes.
    let mut tasks = JoinSet::new();

    let (out, mut outbox) = mpsc::channel::<Event>(64);
    tasks.spawn(async move {
        while let Some(event) = outbox.recv().await {
            if codec::write(&mut w, &event).await.is_err() {
                return;
            }
        }
    });

    let (req_tx, mut requests) = mpsc::channel::<Request>(64);
    let reader = tasks.spawn(async move {
        while let Ok(Some(req)) = codec::read::<_, Request>(&mut r).await {
            if req_tx.send(req).await.is_err() {
                return;
            }
        }
    });

    if handshake(&daemon, &mut requests, &out).await {
        Connection {
            daemon,
            out: out.clone(),
            deltas: None,
            attached: None,
        }
        .run(&mut requests)
        .await;
    }

    reader.abort();
    drop(out);
    // Let the writer finish what is queued — an `Incompatible` most of all,
    // which is useless if the socket closes before it is sent.
    let drained = async { while tasks.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(Duration::from_secs(1), drained).await;
}

/// The first request must be a `Hello` from a client built against the same
/// wire — or a `Shutdown`, which is the one thing a client we are about to
/// refuse still needs to be able to say. Anything else ends the connection.
async fn handshake(
    daemon: &Arc<Daemon>,
    requests: &mut mpsc::Receiver<Request>,
    out: &mpsc::Sender<Event>,
) -> bool {
    match requests.recv().await {
        Some(Request::Shutdown) => {
            daemon.stop();
            false
        }
        Some(Request::Hello { fingerprint }) if fingerprint == WIRE_FINGERPRINT => {
            let pid = std::process::id();
            out.send(Event::Welcome { pid }).await.is_ok()
        }
        Some(Request::Hello { .. }) => {
            let _ = out
                .send(Event::Incompatible {
                    daemon_fingerprint: WIRE_FINGERPRINT,
                })
                .await;
            false
        }
        _ => false,
    }
}

struct Connection {
    daemon: Arc<Daemon>,
    out: mpsc::Sender<Event>,
    /// Tree changes, once the client has subscribed.
    deltas: Option<broadcast::Receiver<Event>>,
    /// The session this client is watching, and the task sending its screen.
    attached: Option<(EntityId, JoinHandle<()>)>,
}

impl Drop for Connection {
    /// Cancelled or finished, the screen task goes too: it holds a sender the
    /// writer would otherwise wait on for ever.
    fn drop(&mut self) {
        self.detach(None);
    }
}

impl Connection {
    async fn run(mut self, requests: &mut mpsc::Receiver<Request>) {
        loop {
            tokio::select! {
                req = requests.recv() => {
                    let Some(req) = req else { break };
                    if !self.handle(req).await {
                        break;
                    }
                }
                delta = next_delta(&mut self.deltas) => {
                    let sent = match delta {
                        Ok(event) => self.out.send(event).await.is_ok(),
                        // Fell behind: start again from a snapshot rather than
                        // guess at what was missed.
                        Err(broadcast::error::RecvError::Lagged(_)) => self.subscribe().await,
                        Err(broadcast::error::RecvError::Closed) => false,
                    };
                    if !sent {
                        break;
                    }
                }
            }
        }
    }

    /// False when the client has gone.
    async fn handle(&mut self, req: Request) -> bool {
        match req {
            Request::Hello { .. } => true,
            Request::Subscribe => self.subscribe().await,
            Request::Attach {
                session,
                cols,
                rows,
            } => {
                self.detach(None);
                let Some(found) = self.daemon.session_soon(session).await else {
                    let message = format!("no session {}", session.0);
                    return self.out.send(Event::Error { message }).await.is_ok();
                };
                // Looking at it is what makes "finished" stop being news. Time
                // spent on it only if the pane stays: the record decides.
                self.daemon.seen(session);
                self.daemon.looked(session);
                found.resize(cols, rows);
                // Counted here rather than inside the task: the task is
                // spawned, not run, and a sweep landing in between would let
                // go of a session somebody is in the act of attaching to.
                let watching = Watching::on(Arc::clone(&found));
                let task = tokio::spawn(send_screen(found, self.out.clone(), watching));
                self.attached = Some((session, task));
                true
            }
            Request::Detach { session } => {
                self.detach(Some(session));
                true
            }
            // Handed to the session's writer, not written here: the write
            // itself blocks for as long as the child takes to read, and this
            // is the one thread every other client is waiting on (T4).
            Request::Input { session, data } => {
                if let Some(found) = self.daemon.session(session) {
                    found.write(&data);
                }
                self.daemon.typed(session);
                true
            }
            Request::Resize {
                session,
                cols,
                rows,
            } => {
                if let Some(found) = self.daemon.session(session) {
                    found.resize(cols, rows);
                }
                true
            }
            Request::History {
                session,
                from,
                count,
            } => {
                let Some(found) = self.daemon.session(session) else {
                    return true;
                };
                let (epoch, from, lines) = found.scrollback(from, count as usize);
                let reply = Event::History {
                    session,
                    epoch,
                    from,
                    lines,
                };
                self.out.send(reply).await.is_ok()
            }
            // Cutting a worktree fetches, and launching resolves a program on
            // PATH; neither belongs on the thread that answers everyone else.
            // The answer comes back on the same connection when it is done.
            Request::Start {
                parent,
                branch,
                prompt,
            } => {
                // A checkout of its own is for a project that was set up for
                // them. The app does not offer the field otherwise; this is
                // for a client that asks anyway.
                if branch.as_deref().is_some_and(|b| !b.trim().is_empty())
                    && !self.daemon.allows_checkouts(parent)
                {
                    let message =
                        "that project is not set up for a checkout of its own per task".to_string();
                    return self.out.send(Event::Error { message }).await.is_ok();
                }
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let started = tokio::task::spawn_blocking(move || {
                        daemon.start_agent(parent, branch, prompt)
                    })
                    .await;
                    let _ = out
                        .send(answer(started, |session| Event::Started { session }))
                        .await;
                });
                true
            }
            Request::Prompt { session, text } => {
                self.daemon.prompt(session, &text);
                self.daemon.typed(session);
                true
            }
            Request::Time { from, to } => {
                report_time(Arc::clone(&self.daemon), self.out.clone(), from, to);
                true
            }
            Request::StartAgain { session } => {
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let started =
                        tokio::task::spawn_blocking(move || daemon.start_again(session)).await;
                    let _ = out
                        .send(answer(started, |session| Event::Started { session }))
                        .await;
                });
                true
            }
            // Registering a folder canonicalises it and asks git what is under
            // it; forgetting one ends what is running in it. Neither belongs on
            // the thread that answers everyone else.
            Request::AddProject { path, agent } => {
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let added =
                        tokio::task::spawn_blocking(move || add_project(&daemon, &path, &agent))
                            .await;
                    let _ = out
                        .send(answer(added, |project| Event::Added { project }))
                        .await;
                });
                true
            }
            Request::SetAccount { project, account } => {
                if let Err(message) = self.daemon.choose_account(project, account.as_deref()) {
                    return self.out.send(Event::Error { message }).await.is_ok();
                }
                true
            }
            Request::SetWaiting { session, on } => {
                if !self.daemon.set_waiting(session, on) {
                    let message = "that session is no longer there".to_string();
                    return self.out.send(Event::Error { message }).await.is_ok();
                }
                true
            }
            Request::OrderProjects { order } => {
                self.daemon.order_projects(&order);
                true
            }
            // A mark on a project: answered only when there is no project.
            Request::SetLater { project, on }
            | Request::SetPriority { project, on }
            | Request::SetElsewhere { project, on }
            | Request::SetIsolated { project, on } => {
                let found = match req {
                    Request::SetLater { .. } => self.daemon.set_later(project, on),
                    Request::SetPriority { .. } => self.daemon.set_priority(project, on),
                    Request::SetElsewhere { .. } => {
                        let now = wf_core::clock::now_ms();
                        self.daemon.set_elsewhere(project, on, now)
                    }
                    _ => self.daemon.set_isolated(project, on),
                };
                if !found {
                    let message = "that project is no longer in the list".to_string();
                    return self.out.send(Event::Error { message }).await.is_ok();
                }
                true
            }
            Request::Forget { project, put_away } => {
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let done = tokio::task::spawn_blocking(move || {
                        daemon.forget_project(project, put_away)
                    })
                    .await;
                    // The row going away is the news, and every client hears
                    // that already. What comes back here is a checkout the
                    // person asked to have put away that would not go, which
                    // the row going away does not say.
                    if let Err(message) = trouble(done) {
                        let _ = out.send(Event::Error { message }).await;
                    }
                });
                true
            }
            // Renames a folder, runs git and renames the conversations kept for
            // it: disk work, and none of it for the thread that answers
            // everyone else.
            Request::MoveProject { project, to } => {
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let moved = tokio::task::spawn_blocking(move || {
                        daemon.move_project(project, std::path::Path::new(&to))
                    })
                    .await;
                    let _ = out.send(answer(moved, |()| Event::Moved { project })).await;
                });
                true
            }
            // Everything stops: the connections, the sessions, the process. The
            // client that asked is about to lose this connection, which is the
            // answer.
            Request::Shutdown => {
                self.daemon.stop();
                false
            }
            // The row goes at once and every client hears that; what comes
            // back here is only the case where it could not be put away.
            Request::Archive { session } | Request::ArchiveAnyway { session } => {
                let anyway = matches!(req, Request::ArchiveAnyway { .. });
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let done = tokio::task::spawn_blocking(move || {
                        if anyway {
                            daemon.archive_anyway(session)
                        } else {
                            daemon.archive(session)
                        }
                    })
                    .await;
                    if let Err(message) = trouble(done) {
                        let _ = out.send(Event::Error { message }).await;
                    }
                });
                true
            }
            // Reads a directory and the start of every transcript in it, which
            // is not for the thread that answers everyone else. Answered to
            // this client alone: it is the one that asked to look.
            Request::ListArchived { project } => {
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let listed =
                        tokio::task::spawn_blocking(move || daemon.archived(project)).await;
                    let event = match listed {
                        Ok(conversations) => Event::Archived {
                            project,
                            conversations,
                        },
                        Err(_) => Event::Error {
                            message: "could not look at what has been put away".to_string(),
                        },
                    };
                    let _ = out.send(event).await;
                });
                true
            }
            // The row coming back is the news, and every client hears that;
            // what comes back here is only the case where it could not be.
            Request::Unarchive { project, id } => {
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let done =
                        tokio::task::spawn_blocking(move || daemon.unarchive(project, &id)).await;
                    if let Err(message) = trouble(done) {
                        let _ = out.send(Event::Error { message }).await;
                    }
                });
                true
            }
            Request::Reclaim { worktree } => {
                let daemon = Arc::clone(&self.daemon);
                let out = self.out.clone();
                tokio::spawn(async move {
                    let done = tokio::task::spawn_blocking(move || daemon.reclaim(worktree)).await;
                    // Nothing to say when it worked: the rows going away is the
                    // whole of the news, and every client hears that.
                    if let Err(message) = trouble(done) {
                        let _ = out.send(Event::Error { message }).await;
                    }
                });
                true
            }
        }
    }

    async fn subscribe(&mut self) -> bool {
        let (entities, deltas) = self.daemon.subscribe();
        self.deltas = Some(deltas);
        self.out.send(Event::Snapshot { entities }).await.is_ok()
    }

    /// Stop sending a screen: this one, or whichever it is when `None`.
    fn detach(&mut self, only: Option<EntityId>) {
        if let Some((id, task)) = &self.attached {
            if only.is_none_or(|want| want == *id) {
                task.abort();
                self.daemon.left(*id);
                self.attached = None;
            }
        }
    }
}

/// Waits forever when not subscribed, so the `select!` arm is simply idle.
async fn next_delta(
    deltas: &mut Option<broadcast::Receiver<Event>>,
) -> Result<Event, broadcast::error::RecvError> {
    match deltas {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// The whole screen first, then only what changes. Tells the client if the
/// child has already gone, since it will not hear it from the tree twice.
async fn send_screen(session: Arc<Session>, out: mpsc::Sender<Event>, watching: Watching) {
    // Held for as long as the frames go out, and dropped however this ends —
    // a detach, a client going away, or this task being cancelled. What it
    // counts is what "nobody is looking at this" means to the reaper.
    let _watching = watching;
    let mut changed = session.watch();
    let mut prev: Option<Grid> = None;
    let mut told_exit = false;
    loop {
        changed.borrow_and_update();
        let grid = session.grid();
        if let Some(frame) = grid.diff(prev.as_ref(), session.id) {
            if out.send(Event::Screen(frame)).await.is_err() {
                return;
            }
        }
        prev = Some(grid);
        if let (false, Some(code)) = (told_exit, session.exit()) {
            told_exit = true;
            let exited = Event::Exited {
                session: session.id,
                code,
            };
            if out.send(exited).await.is_err() {
                return;
            }
        }
        if changed.changed().await.is_err() {
            return;
        }
        tokio::time::sleep(FRAME_GAP).await;
    }
}
