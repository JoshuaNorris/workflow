//! The connection to the daemon, kept up for as long as the app runs.
//!
//! A task of its own: connect, say hello, then relay — requests out, events in
//! as `Msg`s on the channel the keyboard uses. When the connection fails or is
//! lost it says so (`LinkEvent::Down`, with the reason in words) and tries
//! again, every [`RETRY`], forever. The app never waits on it: a lost daemon is
//! a state the screen shows, not a frozen screen.
//!
//! Requests made while there is no connection are dropped, not queued. Keys
//! typed at nothing should go nowhere, and everything else the app asks for is
//! asked again once the link is back — the snapshot that follows `Up`
//! re-attaches the pane.
//!
//! **Nothing answering is not a dead end.** With no daemon there, one is
//! started ([`crate::launch`]); with a daemon there that was built against a
//! different wire, it is asked to stop and replaced. Both used to be a sentence
//! in the pane telling you what to type in another terminal.

use std::io;
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::{self, Sender, UnboundedReceiver, UnboundedSender};

use wf_core::codec;
use wf_core::proto::{Event, Request};
use wf_core::transport::{self, ClientStream};
use wf_core::WIRE_FINGERPRINT;

use crate::launch;
use crate::msg::{LinkEvent, Msg};

/// How long between attempts to reach a daemon that is not answering.
pub const RETRY: Duration = Duration::from_millis(750);

/// Where the loop sends what it wants the daemon to hear. A trait so the loop
/// can be driven in tests with nothing behind it.
pub trait Outbox {
    fn send(&mut self, req: Request);
}

/// The outbox the real app uses: a channel into the link task.
pub struct LinkOutbox(UnboundedSender<Request>);

impl Outbox for LinkOutbox {
    /// Never blocks and never fails loudly: with the task gone the app is on
    /// its way out, and with the connection down the request is moot.
    fn send(&mut self, req: Request) {
        let _ = self.0.send(req);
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
    loop {
        let reason = match transport::connect(&address).await {
            Ok(stream) => match connected(stream, &app, &mut requests).await {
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
                    match launch::start() {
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
        // Wait out the retry, discarding what is asked meanwhile.
        let wait = tokio::time::sleep(RETRY);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                () = &mut wait => break,
                req = requests.recv() => if req.is_none() { return },
            }
        }
    }
}

enum Ended {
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

async fn connected(
    stream: ClientStream,
    app: &Sender<Msg>,
    requests: &mut UnboundedReceiver<Request>,
) -> Ended {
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

    let ended = relay(&mut w, &mut events, app, requests).await;
    reader.abort();
    let _ = w.shutdown().await;
    ended
}

async fn relay(
    w: &mut (impl tokio::io::AsyncWrite + Unpin),
    events: &mut mpsc::Receiver<Result<Event, String>>,
    app: &Sender<Msg>,
    requests: &mut UnboundedReceiver<Request>,
) -> Ended {
    match events.recv().await {
        Some(Ok(Event::Welcome { .. })) => {}
        Some(Ok(Event::Incompatible { .. })) => return Ended::Stale,
        Some(Ok(other)) => return Ended::Lost(format!("unexpected greeting: {other:?}")),
        Some(Err(reason)) => return Ended::Lost(reason),
        None => return Ended::Lost("the daemon closed the connection".into()),
    }
    // Anything asked while there was no connection is stale by now.
    while requests.try_recv().is_ok() {}
    if app.send(Msg::Link(LinkEvent::Up)).await.is_err() {
        return Ended::AppGone;
    }

    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(Ok(event)) => {
                    if app.send(Msg::Daemon(event)).await.is_err() {
                        return Ended::AppGone;
                    }
                }
                Some(Err(reason)) => return Ended::Lost(reason),
                None => return Ended::Lost("the daemon closed the connection".into()),
            },
            req = requests.recv() => match req {
                Some(req) => {
                    if let Err(e) = codec::write(w, &req).await {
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

fn lost_reason(e: &io::Error) -> String {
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
