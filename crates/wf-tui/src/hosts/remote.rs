//! One connection to a daemon on another machine, kept up for as long as the
//! app runs.
//!
//! The same handshake, relay and holding of chosen actions as this machine's
//! link ([`crate::link`]) — the stream is simply the stdin and stdout of an ssh
//! child running the host's relay (`wf-daemon relay`) rather than a local
//! socket. What differs is what happens when nothing answers:
//!
//! * **Nothing is started and nothing is replaced.** The daemon on a host is
//!   that host's business; it is always up there, and a laptop that could kill
//!   it for being built from other code would be a laptop that could take a
//!   whole machine's sessions down by being out of date itself.
//! * **The reason is ssh's own words**, the last thing it said on stderr —
//!   "Permission denied (publickey)", "Connection timed out" — or the relay's,
//!   "the Workflow daemon is not running", which arrives the same way.
//! * **It tries again every [`RETRY`]**, slower than the local link's, because
//!   each try is a process and a TCP handshake rather than a pipe open.

use std::io;
use std::pin::Pin;
use std::process::Stdio;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader, ReadBuf};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc::{self, Sender, UnboundedReceiver};
use tokio::task::JoinHandle;

use wf_core::proto::Request;

use super::{Host, HostNo};
use crate::link::{self, connected, given_up, hold, link_msg, Ended, Held, LinkOutbox};
use crate::msg::{LinkEvent, Msg};

/// How long between attempts at a host that is not answering.
pub const RETRY: Duration = Duration::from_secs(3);

/// How long ssh gets, once its stdout has closed, to finish saying why.
const LAST_WORDS: Duration = Duration::from_secs(2);

/// The program that reaches a host, and what it is told. ssh for a host in
/// the file ([`Dial::ssh`]); the tests point it at the relay directly.
#[derive(Clone, Debug)]
pub struct Dial {
    pub program: String,
    pub args: Vec<String>,
    /// Set in the child's environment. Empty for ssh.
    pub env: Vec<(String, String)>,
}

impl Dial {
    pub fn ssh(host: &Host) -> Dial {
        let (program, args) = host.command();
        Dial {
            program,
            args,
            env: Vec::new(),
        }
    }

    fn start(&self) -> io::Result<Child> {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Its own hidden console, so nothing ssh does to a console can reach
        // the one this app is drawing in.
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd.spawn()
    }
}

/// Start keeping a connection to the host numbered `host`, called `name`.
pub fn spawn(host: HostNo, name: String, dial: Dial, app: Sender<Msg>) -> LinkOutbox {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(run(host, name, dial, app, rx));
    LinkOutbox::new(tx)
}

async fn run(
    host: HostNo,
    name: String,
    dial: Dial,
    app: Sender<Msg>,
    mut requests: UnboundedReceiver<Request>,
) {
    let mut held: Vec<Held> = Vec::new();
    loop {
        let reason = match dial.start() {
            Ok(mut child) => {
                let said = last_words(&mut child);
                let stream = ChildStream {
                    from: child.stdout.take().expect("piped"),
                    to: child.stdin.take().expect("piped"),
                };
                match connected(stream, host, &app, &mut requests, &mut held).await {
                    Ended::AppGone => return,
                    Ended::Stale => {
                        let _ = child.kill().await;
                        format!("{name} runs Workflow built from different code; rebuild it there")
                    }
                    Ended::Lost(reason) => {
                        let _ = tokio::time::timeout(LAST_WORDS, child.wait()).await;
                        let _ = child.kill().await;
                        let said = tokio::time::timeout(LAST_WORDS, said)
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or_default();
                        if said.is_empty() {
                            reason
                        } else {
                            said
                        }
                    }
                }
            }
            Err(e) => format!("could not run {}: {e}", dial.program),
        };
        if app
            .send(link_msg(host, LinkEvent::Down(reason)))
            .await
            .is_err()
        {
            return;
        }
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
        for msg in given_up(&mut held, Instant::now(), host) {
            if app.send(msg).await.is_err() {
                return;
            }
        }
    }
}

/// The last useful line the child writes to stderr, read as it goes so a
/// chatty child never blocks on a full pipe.
fn last_words(child: &mut Child) -> JoinHandle<String> {
    let stderr = child.stderr.take().expect("piped");
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut last = String::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(kept) = worth_saying(&line) {
                last = kept;
            }
        }
        last
    })
}

/// A line of ssh's stderr as the reason a host is unreachable, or nothing
/// for a line that is not one — ssh's notice that it learnt a host key, or a
/// blank line.
fn worth_saying(line: &str) -> Option<String> {
    let line = line.trim();
    if line.is_empty() || line.starts_with("Warning: Permanently added") {
        return None;
    }
    // The relay names itself; the person needs what it said, not who.
    let line = line.strip_prefix("wf-daemon relay: ").unwrap_or(line);
    Some(line.to_string())
}

/// A child's stdout and stdin as one stream, which is all the link needs a
/// connection to be.
struct ChildStream {
    from: ChildStdout,
    to: ChildStdin,
}

impl AsyncRead for ChildStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.from).poll_read(cx, buf)
    }
}

impl AsyncWrite for ChildStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.to).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.to).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.to).poll_shutdown(cx)
    }
}

/// Every host's link, with the app's channel.
pub fn spawn_all(hosts: &[Host], app: &Sender<Msg>) -> Vec<(String, Box<dyn link::Outbox>)> {
    hosts
        .iter()
        .enumerate()
        .map(|(i, host)| {
            let outbox = spawn(
                super::ids::host_number(i),
                host.name.clone(),
                Dial::ssh(host),
                app.clone(),
            );
            (host.name.clone(), Box::new(outbox) as Box<dyn link::Outbox>)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_s_own_words_are_the_reason_and_its_chatter_is_not() {
        assert_eq!(
            worth_saying("josh@155.138.244.109: Permission denied (publickey)."),
            Some("josh@155.138.244.109: Permission denied (publickey).".into())
        );
        assert_eq!(
            worth_saying("Warning: Permanently added 'merger-box' (ED25519) to the list"),
            None
        );
        assert_eq!(worth_saying("   "), None);
        assert_eq!(
            worth_saying("wf-daemon relay: the Workflow daemon is not running (/run/x.sock)"),
            Some("the Workflow daemon is not running (/run/x.sock)".into())
        );
    }

    #[tokio::test]
    async fn a_program_that_is_not_there_is_said_by_name() {
        let (tx, mut rx) = mpsc::channel(8);
        let dial = Dial {
            program: "wf-no-such-program-anywhere".into(),
            args: Vec::new(),
            env: Vec::new(),
        };
        let _outbox = spawn(1, "box".into(), dial, tx);
        let msg = rx.recv().await.expect("a word about the link");
        let Msg::HostLink(1, LinkEvent::Down(reason)) = msg else {
            panic!("expected the host's link down, got {msg:?}");
        };
        assert!(reason.contains("wf-no-such-program-anywhere"), "{reason}");
    }
}
