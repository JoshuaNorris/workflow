//! The listener the agents POST to, and what a live run leaves behind.
//!
//! One server for the daemon rather than one per session: a port on loopback,
//! a URL carrying the agent's own row id, and a bearer token per agent. Any
//! local process can reach a loopback port on Windows, so the token is what
//! stands between another process and a session's status.
//!
//! Everything version-specific about a payload is in the parent module. This
//! file only reads HTTP, checks who is asking, and hands over what it was
//! given.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use crate::rand;

use super::HookEvent;

/// The loopback listener. One for the daemon, not one per session.
pub struct HookServer {
    addr: SocketAddr,
    tokens: Mutex<HashMap<u64, String>>,
    events: mpsc::UnboundedSender<(u64, HookEvent)>,
    /// Every payload, kept, when somebody asked for them. See [`Recorder`].
    recorder: Option<Recorder>,
}

/// **What arrived, kept as it arrived** — `WORKFLOW_HOOK_LOG=<file>` and
/// nothing otherwise.
///
/// This exists because of what T20 is: two events the red dot is made of, read
/// out of documentation, never once seen. The way to stop guessing is to run
/// the real thing and keep what it sent, and a person answering permission
/// prompts in a pane cannot also be reading a terminal. So a live run leaves a
/// file instead, one JSON object per line, which is a thing two people can
/// argue about afterwards.
///
/// It records **refusals as well**, because "nothing arrived" and "something
/// arrived and we turned it away" are the two answers a live run is trying to
/// tell apart, and they look identical from the row.
///
/// Off unless asked for: the port is reachable by anything local, and a log
/// nobody asked for is a disk anything local can fill.
struct Recorder {
    path: std::path::PathBuf,
    file: Mutex<std::fs::File>,
}

impl Recorder {
    /// One, if the environment asks for one. A path we cannot open is said
    /// once and then not mentioned again — a recording is never worth failing
    /// a launch over.
    fn asked_for() -> Option<Recorder> {
        let path = std::env::var("WORKFLOW_HOOK_LOG").ok()?;
        let path = path.trim();
        if path.is_empty() {
            return None;
        }
        match Recorder::at(std::path::Path::new(path)) {
            Ok(recorder) => Some(recorder),
            Err(e) => {
                eprintln!("wf-daemon: cannot keep hook payloads in {path}: {e}");
                None
            }
        }
    }

    /// One at a named file, appending to whatever is there. Appending rather
    /// than truncating on purpose: a live run is usually several launches, and
    /// the second one wanting the first one's payloads is the normal case.
    fn at(path: &std::path::Path) -> io::Result<Recorder> {
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        Ok(Recorder {
            path: path.to_path_buf(),
            file: Mutex::new(
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)?,
            ),
        })
    }

    /// One line: when, whose, what it called itself, whether we took it, and
    /// the payload — as JSON where it is JSON, as text where it is not, so a
    /// body that is neither still lands somewhere a person can see it.
    fn keep(&self, agent: Option<u64>, event: &str, accepted: bool, body: &str) {
        use std::io::Write;
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_millis())
            .unwrap_or_default();
        let payload: serde_json::Value = serde_json::from_str(body)
            .unwrap_or_else(|_| serde_json::Value::String(body.to_string()));
        let line = serde_json::json!({
            "at": at,
            "agent": agent,
            "event": event,
            "accepted": accepted,
            "body": payload,
        });
        if let Ok(mut file) = self.file.lock() {
            let _ = writeln!(file, "{line}");
            let _ = file.flush();
        }
    }
}

/// The most we will read of one POST. Generous for a hook payload, and a limit
/// rather than none, because the port is reachable by anything local.
const MAX_BODY: usize = 1 << 20;

/// And the most of its request line and headers, for the same reason.
const MAX_HEAD: usize = 16 * 1024;

/// How long one connection may take to say what it wants. A hook that has not
/// finished asking by now is not a hook.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(10);

impl HookServer {
    /// Take a port on loopback. Answers with the server and the stream of
    /// events every agent will report on.
    pub async fn bind() -> io::Result<(Arc<HookServer>, Hooks, TcpListener)> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let (events, rx) = mpsc::unbounded_channel();
        let server = Arc::new(HookServer {
            addr,
            tokens: Mutex::new(HashMap::new()),
            events,
            recorder: Recorder::asked_for(),
        });
        Ok((server, rx, listener))
    }

    /// Give this agent a token and its own URL. Called before the process is
    /// spawned, which is the whole point of minting the id ourselves.
    pub fn register(&self, agent: u64) -> String {
        let token = rand::token();
        self.tokens
            .lock()
            .expect("hook tokens")
            .insert(agent, token.clone());
        token
    }

    pub fn forget(&self, agent: u64) {
        self.tokens.lock().expect("hook tokens").remove(&agent);
    }

    pub fn url(&self, agent: u64) -> String {
        format!("http://127.0.0.1:{}/hooks/{agent}", self.addr.port())
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Where payloads are being kept, if they are. Said out loud at startup:
    /// a recording nobody knows is running is a recording nobody reads.
    pub fn recording(&self) -> Option<&std::path::Path> {
        self.recorder.as_ref().map(|r| r.path.as_path())
    }

    /// Serve until the listener is dropped.
    pub async fn run(self: Arc<Self>, listener: TcpListener) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let server = Arc::clone(&self);
            tokio::spawn(async move {
                // **Every connection is on a clock, and the clock starts before
                // the token is checked.** Reading a request is the part of this
                // an unauthorised caller controls: a `Content-Length` that
                // never arrives, or a header line with no end to it, would
                // otherwise hold a task and its buffers open for ever, and
                // nothing caps how many of those another local process may
                // open at once.
                let _ = tokio::time::timeout(PATIENCE, server.one(stream)).await;
            });
        }
    }

    async fn one(&self, mut stream: TcpStream) -> io::Result<()> {
        let (r, mut w) = stream.split();
        // Capped, so the head of a request cannot grow without limit either.
        let mut reader = BufReader::new(r).take(MAX_HEAD as u64);

        let mut line = String::new();
        reader.read_line(&mut line).await?;
        let mut words = line.split_whitespace();
        let method = words.next().unwrap_or_default().to_string();
        let target = words.next().unwrap_or_default().to_string();

        let mut length = 0usize;
        let mut bearer = String::new();
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header).await? == 0 || header.trim().is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').unwrap_or_default();
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().unwrap_or(0),
                "authorization" => {
                    let value = value.trim();
                    bearer = value
                        .strip_prefix("Bearer ")
                        .unwrap_or(value)
                        .trim()
                        .to_string();
                }
                _ => {}
            }
        }

        // The head's budget is spent; the body gets its own.
        let mut reader = reader.into_inner().take(MAX_BODY as u64);
        let mut body = vec![0u8; length.min(MAX_BODY)];
        reader.read_exact(&mut body).await?;
        let body = String::from_utf8_lossy(&body);

        let answer = match method == "POST" && self.accept(&target, &bearer, &body) {
            true => "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
            // Deliberately the same answer for a bad token and an unknown
            // agent: neither tells a caller which it got wrong.
            false => "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        };
        w.write_all(answer.as_bytes()).await?;
        w.flush().await
    }

    /// Authorise and deliver. False means the answer is a 401.
    fn accept(&self, target: &str, bearer: &str, body: &str) -> bool {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let named = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .and_then(|id| id.parse::<u64>().ok());
        let event = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("event="))
            .unwrap_or_default();
        let taken = self.deliver(named, event, bearer, body);
        if let Some(recorder) = &self.recorder {
            recorder.keep(named, event, taken, body);
        }
        taken
    }

    fn deliver(&self, named: Option<u64>, event: &str, bearer: &str, body: &str) -> bool {
        let Some(agent) = named else { return false };
        let expected = self
            .tokens
            .lock()
            .expect("hook tokens")
            .get(&agent)
            .cloned();
        // Not constant-time. The token is 128 bits over loopback and the
        // attacker who could use a timing difference here can read our memory.
        if expected.is_none_or(|want| want != bearer) {
            return false;
        }
        if let Some(event) = HookEvent::parse(event, body) {
            let _ = self.events.send((agent, event));
        }
        true
    }
}

/// Every agent's reports, in the order they arrive.
pub type Hooks = mpsc::UnboundedReceiver<(u64, HookEvent)>;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_run_leaves_a_line_per_payload_including_the_ones_we_turned_away() {
        // The point of keeping refusals: "nothing arrived" and "something
        // arrived and we turned it away" are the two answers a live run is
        // trying to tell apart, and from the row they look the same (T20).
        let dir = std::env::temp_dir().join(format!("wf-hooklog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("hooks.jsonl");
        let recorder = Recorder::at(&path).expect("a log");

        recorder.keep(
            Some(7),
            "PermissionRequest",
            true,
            r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#,
        );
        recorder.keep(None, "Stop", false, "not json at all");

        let lines: Vec<serde_json::Value> = std::fs::read_to_string(&path)
            .expect("the log")
            .lines()
            .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
            .collect();
        assert_eq!(lines.len(), 2);

        assert_eq!(lines[0]["agent"], 7);
        assert_eq!(lines[0]["event"], "PermissionRequest");
        assert_eq!(lines[0]["accepted"], true);
        // The payload is kept as JSON, so the file can be read back with a
        // JSON reader rather than a regular expression.
        assert_eq!(lines[0]["body"]["tool_name"], "Bash");
        assert!(lines[0]["at"].as_u64().is_some_and(|at| at > 0));

        assert_eq!(lines[1]["accepted"], false);
        assert_eq!(lines[1]["agent"], serde_json::Value::Null);
        // A body that is not JSON is still a body somebody has to be able to
        // read.
        assert_eq!(lines[1]["body"], "not json at all");

        // And a second recorder carries on the same file rather than emptying
        // it: a live run is several launches.
        Recorder::at(&path)
            .expect("a log")
            .keep(Some(8), "Stop", true, "{}");
        assert_eq!(
            std::fs::read_to_string(&path)
                .expect("the log")
                .lines()
                .count(),
            3
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
