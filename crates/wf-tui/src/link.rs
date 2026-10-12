//! The connection to the daemon, kept up for as long as the app runs.
//!
//! A task of its own: connect, say hello, then relay — requests out, events in
//! as `Msg`s on the channel the keyboard uses. When the connection fails or is
//! lost it says so (`LinkEvent::Down`, with the reason in words) and tries
//! again, every [`RETRY`], forever. The app never waits on it: a lost daemon is
//! a state the screen shows, not a frozen screen.
//!
//! Requests made while there is no connection are sorted in two, by
//! [`Request::keep`]. Keys typed at nothing go nowhere, and so does everything
//! the app asks again for itself once the link is back — the snapshot that
//! follows `Up` re-attaches the pane. **What a person confirmed or chose is
//! held** for [`HOLD`] and sent when the link returns, because nothing else
//! told them it happened and a blip is not an answer. If the link has not come
//! back by then it is reported as not done, in the same panel as anything else
//! that did not work: an action that quietly lands a minute after the person
//! gave up on it is its own kind of wrong.
//!
//! **Nothing answering is not a dead end.** With no daemon there, one is
//! started ([`crate::launch`]); with a daemon there that was built against a
//! different wire, it is asked to stop and replaced. Both used to be a sentence
//! in the pane telling you what to type in another terminal.

use std::io;
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc::{self, Sender, UnboundedReceiver, UnboundedSender};

use wf_core::codec;
use wf_core::proto::{Event, Keep, Request};
use wf_core::transport;
use wf_core::WIRE_FINGERPRINT;

use crate::hosts::ids::{self, HostNo, LOCAL};
use crate::launch;
use crate::msg::{LinkEvent, Msg};

/// How long between attempts to reach a daemon that is not answering.
pub const RETRY: Duration = Duration::from_millis(750);

/// How long a deliberate action waits for the link to come back before the
/// person is told it did not happen.
///
/// Five seconds, which is six or seven attempts at [`RETRY`]. Long enough to
/// cover the two things this is actually for — a daemon being replaced, and a
/// socket dropping under a reconnect already on its way — and short enough
/// that nobody has moved on by the time they hear. Seconds rather than minutes
/// is the whole of the point: the alternative to saying so is the action
/// landing long after it was given up on.
pub const HOLD: Duration = Duration::from_secs(5);

/// Where the loop sends what it wants the daemon to hear. A trait so the loop
/// can be driven in tests with nothing behind it.
pub trait Outbox {
    fn send(&mut self, req: Request);
}

/// The outbox the real app uses: a channel into the link task.
pub struct LinkOutbox(UnboundedSender<Request>);

impl LinkOutbox {
    pub(crate) fn new(tx: UnboundedSender<Request>) -> LinkOutbox {
        LinkOutbox(tx)
    }
}

impl Outbox for LinkOutbox {
    /// Never blocks and never fails loudly. The only way this fails at all is
    /// with the link task gone, which happens once, as the app exits; what
    /// survives a connection that is merely down is decided inside the task,
    /// where [`Request::keep`] can be acted on.
    fn send(&mut self, req: Request) {
        let _ = self.0.send(req);
    }
}

/// A deliberate action waiting for the link to come back.
pub(crate) struct Held {
    req: Request,
    /// What to call it if it never gets sent.
    what: &'static str,
    since: Instant,
}

/// Keep `req` for the next connection, or let it go — whichever the wire says
/// it is.
pub(crate) fn hold(held: &mut Vec<Held>, req: Request) {
    if let Keep::UntilSent(what) = req.keep() {
        held.push(Held {
            req,
            what,
            since: Instant::now(),
        });
    }
}

/// Give up on anything held longer than [`HOLD`], and say what it was.
///
/// Ridden on the retry clock rather than given a timer of its own, so it is
/// never more than one [`RETRY`] late — which against [`HOLD`] is noise, and
/// one fewer thing in a `select!` that has to stay cancel-safe.
pub(crate) fn given_up(held: &mut Vec<Held>, now: Instant, host: HostNo) -> Vec<Msg> {
    let mut said = Vec::new();
    held.retain(|h| {
        if now.duration_since(h.since) < HOLD {
            return true;
        }
        said.push(link_msg(
            host,
            LinkEvent::Failed(format!("{} never reached the background process", h.what)),
        ));
        false
    });
    said
}

/// What the app hears about a link: this machine's in the words it always
/// used, a host's with the host's number on it.
pub(crate) fn link_msg(host: HostNo, event: LinkEvent) -> Msg {
    if host == LOCAL {
        Msg::Link(event)
    } else {
        Msg::HostLink(host, event)
    }
}

/// What the app hears a daemon say: this machine's as it was said, a host's
/// with every id in it tagged with the host (see [`ids`]).
fn daemon_msg(host: HostNo, event: Event) -> Msg {
    if host == LOCAL {
        Msg::Daemon(event)
    } else {
        Msg::HostDaemon(host, ids::tag_event(event, host))
    }
}

/// Start keeping a connection to the daemon at `address`.
pub fn spawn(address: String, app: Sender<Msg>) -> LinkOutbox {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(run(address, app, rx));
    LinkOutbox(tx)
}

async fn run(address: String, app: Sender<Msg>, mut requests: UnboundedReceiver<Request>) {
    // When we last started one, so a daemon that will not stay up is not
    // started again on every retry.
    let mut started: Option<Instant> = None;
    // Whether we have already replaced a daemon for being built from different
    // code. Twice means the one on disk is the wrong one, and starting a third
    // would loop for ever.
    let mut replaced = false;
    // What a person chose while there was nothing to send it to. Carried
    // across connections on purpose: it is the only thing here that outlives
    // one.
    let mut held: Vec<Held> = Vec::new();
    loop {
        let reason = match transport::connect(&address).await {
            Ok(stream) => match connected(stream, LOCAL, &app, &mut requests, &mut held).await {
                Ended::AppGone => return,
                Ended::Lost(reason) => {
                    replaced = false;
                    reason
                }
                Ended::Stale if replaced => {
                    "the daemon beside this app was built from different code; rebuild it".into()
                }
                Ended::Stale => {
                    replaced = true;
                    // Ours to replace. The mismatch is symmetric — the daemon
                    // may be from an older build or a newer one, and the
                    // handshake cannot tell which — but either way nothing can
                    // be said to it, and the binary beside this app is the one
                    // we can start.
                    let _ = shutdown(&address).await;
                    started = None;
                    "replacing a daemon built from different code".into()
                }
            },
            Err(e) => {
                let why = unreachable_reason(&e);
                if launch::worth_trying(&why, started, Instant::now()) {
                    started = Some(Instant::now());
                    match launch::start().await {
                        Ok(pid) => format!("starting the background process ({pid})"),
                        Err(e) => e.to_string(),
                    }
                } else {
                    why
                }
            }
        };
        if app.send(Msg::Link(LinkEvent::Down(reason))).await.is_err() {
            return;
        }
        // Wait out the retry. What is asked meanwhile is kept only if a person
        // chose it; the rest is stale by the time there is a daemon to send it
        // to.
        let wait = tokio::time::sleep(RETRY);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => break,
                req = requests.recv() => match req {
                    Some(req) => hold(&mut held, req),
                    None => return,
                },
            }
        }
        for msg in given_up(&mut held, Instant::now(), LOCAL) {
            if app.send(msg).await.is_err() {
                return;
            }
        }
    }
}

pub(crate) enum Ended {
    /// The app has stopped listening; so does the link.
    AppGone,
    Lost(String),
    /// A daemon built against a different wire. There is nothing to say to it
    /// and nothing to wait for; it is replaced.
    Stale,
}

/// Ask whatever is listening to stop, and say nothing else.
///
/// Sent before any handshake, which is the point: the client that most needs to
/// say this is one the daemon has just refused as incompatible. Whether it is
/// heard cannot be known from here — the daemon answers by going away.
pub async fn shutdown(address: &str) -> io::Result<()> {
    let mut stream = transport::connect(address).await?;
    codec::write(&mut stream, &Request::Shutdown).await?;
    stream.shutdown().await
}

/// One connection, from the handshake until it ends: this machine's socket,
/// or a host's relay on the stdin and stdout of an ssh child.
pub(crate) async fn connected<S>(
    stream: S,
    host: HostNo,
    app: &Sender<Msg>,
    requests: &mut UnboundedReceiver<Request>,
    held: &mut Vec<Held>,
) -> Ended
where
    S: AsyncRead + AsyncWrite + Send + 'static,
{
    let (mut r, mut w) = tokio::io::split(stream);
    let hello = Request::Hello {
        fingerprint: WIRE_FINGERPRINT,
    };
    if let Err(e) = codec::write(&mut w, &hello).await {
        return Ended::Lost(lost_reason(&e));
    }

    // The codec is not cancel-safe, so the socket is read on a task of its own
    // and whole events come over a channel.
    let (tx, mut events) = mpsc::channel::<Result<Event, String>>(64);
    let reader = tokio::spawn(async move {
        loop {
            let next = match codec::read::<_, Event>(&mut r).await {
                Ok(Some(event)) => Ok(event),
                Ok(None) => Err("the daemon closed the connection".to_string()),
                Err(e) => Err(lost_reason(&e)),
            };
            let last = next.is_err();
            if tx.send(next).await.is_err() || last {
                return;
            }
        }
    });

    let ended = relay(&mut w, host, &mut events, app, requests, held).await;
    reader.abort();
    let _ = w.shutdown().await;
    ended
}

async fn relay(
    w: &mut (impl tokio::io::AsyncWrite + Unpin),
    host: HostNo,
    events: &mut mpsc::Receiver<Result<Event, String>>,
    app: &Sender<Msg>,
    requests: &mut UnboundedReceiver<Request>,
    held: &mut Vec<Held>,
) -> Ended {
    match events.recv().await {
        Some(Ok(Event::Welcome { .. })) => {}
        Some(Ok(Event::Incompatible { .. })) => return Ended::Stale,
        Some(Ok(other)) => return Ended::Lost(format!("unexpected greeting: {other:?}")),
        Some(Err(reason)) => return Ended::Lost(reason),
        None => return Ended::Lost("the daemon closed the connection".into()),
    }
    // Anything typed while there was no connection is stale by now. **What a
    // person chose is not**, and this is where the bug lived: a "forget this
    // project" confirmed a few milliseconds before this handshake finished was
    // thrown out as stale although the connection was already back.
    while let Ok(req) = requests.try_recv() {
        hold(held, req);
    }
    // Held actions first, ahead of whatever the app asks for on hearing that
    // the link is up. One that cannot be written stays at the front and goes
    // to the next connection along with the rest.
    while !held.is_empty() {
        if let Err(e) = codec::write(w, &held[0].req).await {
            return Ended::Lost(lost_reason(&e));
        }
        held.remove(0);
    }
    // A host's link subscribes for itself. On this machine the app asks, on
    // hearing `Up`; a request with no id in it would not know which of the
    // links to go down.
    if host != LOCAL {
        if let Err(e) = codec::write(w, &Request::Subscribe).await {
            return Ended::Lost(lost_reason(&e));
        }
    }
    if app.send(link_msg(host, LinkEvent::Up)).await.is_err() {
        return Ended::AppGone;
    }

    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(Ok(event)) => {
                    if app.send(daemon_msg(host, event)).await.is_err() {
                        return Ended::AppGone;
                    }
                }
                Some(Err(reason)) => return Ended::Lost(reason),
                None => return Ended::Lost("the daemon closed the connection".into()),
            },
            req = requests.recv() => match req {
                Some(req) => {
                    if let Err(e) = codec::write(w, &req).await {
                        // The socket went while this was on its way out. If a
                        // person chose it, they have had no sign either way,
                        // so it goes to the next connection rather than down
                        // with this one.
                        hold(held, req);
                        return Ended::Lost(lost_reason(&e));
                    }
                }
                None => return Ended::AppGone,
            },
        }
    }
}

/// Why nothing answered, in words for the pane.
fn unreachable_reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => "not running".into(),
        io::ErrorKind::PermissionDenied => "the daemon's socket belongs to someone else".into(),
        _ => e.to_string(),
    }
}

pub(crate) fn lost_reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::UnexpectedEof
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::ConnectionReset => "the daemon went away".into(),
        _ => e.to_string(),
    }
}

/// The address to use: the daemon for `WORKFLOW_INSTANCE`, as the daemon
/// itself chooses it.
pub fn address() -> String {
    transport::address(&transport::instance())
}

#[cfg(test)]
mod tests {
    use super::*;

    use wf_core::proto::EntityId;

    const PROJECT: EntityId = EntityId(7);
    const SESSION: EntityId = EntityId(9);

    fn forget() -> Request {
        Request::Forget {
            project: PROJECT,
            put_away: false,
        }
    }

    fn typing() -> Request {
        Request::Input {
            session: SESSION,
            data: b"ls\r".to_vec(),
        }
    }

    /// What was actually written, read back off the wire the way the daemon
    /// would read it.
    async fn on_the_wire(mut bytes: &[u8]) -> Vec<Request> {
        let mut sent = Vec::new();
        while let Ok(Some(req)) = codec::read::<_, Request>(&mut bytes).await {
            sent.push(req);
        }
        sent
    }

    /// One reconnection: `asked` was put in the outbox while there was nothing
    /// to send it to, and then a daemon answers the handshake. What comes back
    /// is what reached the socket.
    async fn after_the_link_comes_back(asked: Vec<Request>) -> Vec<Request> {
        let (outbox, mut requests) = mpsc::unbounded_channel();
        for req in asked {
            outbox.send(req).expect("the link is listening");
        }
        // Closed, so the relay returns once it has nothing left to do rather
        // than waiting on a daemon this test does not have.
        drop(outbox);

        let (daemon, mut events) = mpsc::channel(8);
        daemon
            .send(Ok(Event::Welcome { pid: 1 }))
            .await
            .expect("a greeting");
        let (app, _inbox) = mpsc::channel(8);

        let mut wire = Vec::new();
        let mut held = Vec::new();
        relay(
            &mut wire,
            LOCAL,
            &mut events,
            &app,
            &mut requests,
            &mut held,
        )
        .await;
        on_the_wire(&wire).await
    }

    /// **The one that bit.** Confirmed a few milliseconds before the handshake
    /// finished, it used to be thrown away as stale although the connection
    /// was already back.
    #[tokio::test]
    async fn a_forget_confirmed_during_the_reconnect_reaches_the_daemon() {
        let sent = after_the_link_comes_back(vec![typing(), forget()]).await;
        assert_eq!(sent, vec![forget()], "and the keys with it went nowhere");
    }

    #[tokio::test]
    async fn typing_while_the_link_is_down_still_goes_nowhere() {
        let sent = after_the_link_comes_back(vec![
            typing(),
            Request::Resize {
                session: SESSION,
                cols: 80,
                rows: 24,
            },
            Request::Attach {
                session: SESSION,
                cols: 80,
                rows: 24,
            },
            Request::History {
                session: SESSION,
                from: 0,
                count: 40,
            },
        ])
        .await;
        assert!(sent.is_empty(), "{sent:?}");
    }

    fn held_for(ago: Duration) -> Vec<Held> {
        vec![Held {
            req: forget(),
            what: "forgetting that project",
            since: Instant::now()
                .checked_sub(ago)
                .expect("a machine that has been up a moment"),
        }]
    }

    #[tokio::test]
    async fn a_held_action_the_link_never_came_back_for_is_reported_as_not_done() {
        let mut held = held_for(HOLD + Duration::from_millis(1));
        let said = given_up(&mut held, Instant::now(), LOCAL);
        assert!(held.is_empty(), "it is not held for ever");
        let [Msg::Link(LinkEvent::Failed(message))] = said.as_slice() else {
            panic!("expected one failure, got {said:?}");
        };
        assert!(
            message.contains("forgetting that project"),
            "it names what did not happen: {message}"
        );
    }

    #[tokio::test]
    async fn one_that_has_only_just_been_asked_for_is_still_waiting() {
        let mut held = held_for(Duration::ZERO);
        assert!(given_up(&mut held, Instant::now(), LOCAL).is_empty());
        assert_eq!(held.len(), 1);
    }
}
