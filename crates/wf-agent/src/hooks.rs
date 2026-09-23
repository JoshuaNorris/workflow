//! The channel the agent reports on.
//!
//! Claude Code supports a `"type": "http"` hook that POSTs the hook payload
//! straight to a URL with headers of our choosing (L4 D1, verified live). That
//! one fact deletes nebula's entire hook layer: no script on disk, no shell, no
//! `curl`, no Windows quoting, no `.ps1`/`.sh` fork, no "is this hook from a
//! foreign session" problem. Their installer is 1,024 lines. This file is the
//! whole of ours.
//!
//! Two halves:
//!
//! * [`Settings`] writes a small JSON file per session and the launch passes it
//!   with `--settings`. Hooks from `--settings` **merge** with the user's own
//!   (verified: our Stop hook fired *and* Josh's `archive-flush.ps1` ran), so
//!   we never write to a file he owns and there is nothing to clean up if the
//!   daemon dies.
//! * [`HookServer`] is the listener they POST to: loopback, one URL per agent,
//!   a bearer token per agent. Any local process can reach a loopback port on
//!   Windows, so the token is what stands between another process and a
//!   session's status.
//!
//! `SessionStart` is not asked for. HTTP hooks are not supported for it
//! (verified), and minting our own session id (L4 D3) means we never needed it.

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use crate::rand;

/// The events we ask for, and why each one is worth a row in the file:
/// what starts a turn, what a turn is doing, what stops it, and what a
/// subagent is up to — the last pair being the spike's finding and the reason
/// a green dot can be trusted at all.
pub const EVENTS: &[&str] = &[
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "Notification",
    "SubagentStart",
    "SubagentStop",
    "Stop",
    "StopFailure",
    "SessionEnd",
];

/// What the agent just did, in our vocabulary rather than Claude Code's.
///
/// This is the seam: everything version-specific about the payload dies here,
/// and [`crate::status`] — the part that must be right — sees only these.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum HookEvent {
    /// A turn started. Note that a subagent finishing arrives this way too, as
    /// a prompt nobody typed; the session really is working again, so the
    /// meaning holds. Naming a row from one only works for the first.
    Prompt {
        text: String,
    },
    /// A tool is about to run.
    Tool {
        name: String,
    },
    /// A tool finished — which is also the first word that a permission was
    /// answered, because saying yes fires no hook of its own.
    ToolDone,
    /// It wants a person: a permission, a question it asked, an idle prompt.
    Asking,
    SubagentStart {
        id: String,
    },
    SubagentStop {
        id: String,
        /// Every subagent the agent itself still considers live, if it said.
        ///
        /// `background_tasks` is **empty on `Stop`** — that is the spike's
        /// finding and the reason the turn cannot be gated on that payload —
        /// but on `SubagentStop` it is a full list, taken before the one
        /// stopping is removed. So it is an authoritative snapshot, and the
        /// status machine prefers it to its own running count: a
        /// `SubagentStart` that never arrived, or a `SubagentStop` dropped on
        /// the floor, heals on the next one rather than holding a row yellow
        /// for ever.
        live: Option<Vec<String>>,
    },
    /// The foreground turn ended. Whether that means *finished* is the status
    /// machine's business, not this file's.
    Stopped {
        last_message: Option<String>,
    },
    /// The turn ended badly — rate limited, overloaded, out of credit.
    Failed {
        why: String,
    },
    /// The session is over.
    Ended,
}

/// The payload, as much of it as we read. Everything is optional: this is
/// another program's internal JSON and a missing field must never be an error.
#[derive(Deserialize, Default)]
struct Payload {
    hook_event_name: Option<String>,
    tool_name: Option<String>,
    agent_id: Option<String>,
    prompt: Option<String>,
    last_assistant_message: Option<String>,
    /// `Notification` only, and the one field here nobody has seen live: the
    /// plan names `permission_prompt`, `idle_prompt` and `agent_needs_input`,
    /// none of which fired in a headless run. Read liberally, below.
    notification_type: Option<String>,
    message: Option<String>,
    /// `StopFailure` only.
    error: Option<String>,
    error_kind: Option<String>,
    /// What the agent says is running behind it. Empty on `Stop`, whatever is
    /// really happening; a true list on `SubagentStop`.
    background_tasks: Option<Vec<BackgroundTask>>,
}

#[derive(Deserialize, Default)]
struct BackgroundTask {
    id: Option<String>,
    /// `"subagent"` for the ones we gate on. Anything else — a cron, whatever
    /// comes next — is somebody else's business and is not counted.
    #[serde(rename = "type")]
    kind: Option<String>,
    status: Option<String>,
}

impl HookEvent {
    /// Turn one POST into an event. `event` is the name from the query string,
    /// used only when the body does not name itself.
    pub fn parse(event: &str, body: &str) -> Option<HookEvent> {
        let payload: Payload = serde_json::from_str(body).unwrap_or_default();
        let name = payload.hook_event_name.as_deref().unwrap_or(event);
        match name {
            "UserPromptSubmit" => Some(HookEvent::Prompt {
                text: payload.prompt.unwrap_or_default(),
            }),
            "PreToolUse" => {
                let name = payload.tool_name.unwrap_or_default();
                // The one tool that means "stopped, wants you" rather than
                // "working": it is the agent asking a question outright.
                if name == "AskUserQuestion" {
                    Some(HookEvent::Asking)
                } else {
                    Some(HookEvent::Tool { name })
                }
            }
            "PostToolUse" => Some(HookEvent::ToolDone),
            "PermissionRequest" => Some(HookEvent::Asking),
            "Notification" => wants_a_person(&payload).then_some(HookEvent::Asking),
            "SubagentStart" => Some(HookEvent::SubagentStart {
                id: payload.agent_id.unwrap_or_default(),
            }),
            "SubagentStop" => {
                let id = payload.agent_id.unwrap_or_default();
                let live = payload.background_tasks.map(|tasks| {
                    tasks
                        .into_iter()
                        .filter(|task| {
                            task.kind.as_deref() == Some("subagent")
                                && task.status.as_deref() == Some("running")
                        })
                        .filter_map(|task| task.id)
                        // The one that is stopping is still in the list it
                        // came with; it is stopping, so it is not live.
                        .filter(|task| *task != id)
                        .collect()
                });
                Some(HookEvent::SubagentStop { id, live })
            }
            "Stop" => Some(HookEvent::Stopped {
                last_message: payload.last_assistant_message.filter(|m| !m.is_empty()),
            }),
            "StopFailure" => Some(HookEvent::Failed {
                why: payload
                    .error_kind
                    .or(payload.error)
                    .or(payload.message)
                    .unwrap_or_else(|| "the turn failed".to_string()),
            }),
            "SessionEnd" => Some(HookEvent::Ended),
            _ => None,
        }
    }
}

/// Whether a `Notification` is one that wants a human.
///
/// Read by what it says rather than by an exact set, because the set is
/// undocumented and was not observed live. A notification we do not recognise
/// is ignored, which is the safe direction: a missed red dot is a dot that
/// stays yellow, and a wrong red dot is a lie.
fn wants_a_person(payload: &Payload) -> bool {
    let what = payload
        .notification_type
        .clone()
        .or_else(|| payload.message.clone())
        .unwrap_or_default()
        .to_ascii_lowercase();
    [
        "permission",
        "idle",
        "needs_input",
        "needs input",
        "waiting",
    ]
    .iter()
    .any(|word| what.contains(word))
}

/// The per-session settings file.
pub struct Settings;

impl Settings {
    /// Write the hooks for one agent into `dir`, and answer with the path to
    /// pass as `--settings`.
    ///
    /// A file rather than an inline JSON string: a large blob on a Windows
    /// command line is a quoting hazard for no benefit.
    pub fn write(dir: &Path, agent: u64, url: &str, token: &str) -> io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("hooks-{agent}.json"));
        std::fs::write(&path, Self::json(url, token))?;
        Ok(path)
    }

    /// The file's contents. Built by hand rather than with a serializer: it is
    /// a fixed shape, and this way the one thing worth reading — what the hook
    /// actually says — is right here.
    pub fn json(url: &str, token: &str) -> String {
        let events: Vec<String> = EVENTS
            .iter()
            .map(|event| {
                format!(
                    r#""{event}":[{{"hooks":[{{"type":"http","url":"{url}?event={event}","headers":{{"Authorization":"Bearer {token}"}}}}]}}]"#
                )
            })
            .collect();
        format!(r#"{{"hooks":{{{}}}}}"#, events.join(","))
    }
}

/// The loopback listener. One for the daemon, not one per session.
pub struct HookServer {
    addr: SocketAddr,
    tokens: Mutex<HashMap<u64, String>>,
    events: mpsc::UnboundedSender<(u64, HookEvent)>,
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
        let Some(agent) = path
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .and_then(|id| id.parse::<u64>().ok())
        else {
            return false;
        };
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
        let event = query
            .split('&')
            .find_map(|pair| pair.strip_prefix("event="))
            .unwrap_or_default();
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

    const STOP: &str = r#"{"session_id":"s","hook_event_name":"Stop","last_assistant_message":"done","background_tasks":[],"session_crons":[]}"#;

    #[test]
    fn a_stop_carries_the_last_thing_it_said() {
        assert_eq!(
            HookEvent::parse("Stop", STOP),
            Some(HookEvent::Stopped {
                last_message: Some("done".into())
            })
        );
    }

    #[test]
    fn the_body_names_the_event_even_when_the_query_lies() {
        assert_eq!(
            HookEvent::parse("PreToolUse", STOP),
            Some(HookEvent::Stopped {
                last_message: Some("done".into())
            })
        );
    }

    #[test]
    fn a_subagent_stopping_brings_the_whole_list_with_it() {
        // Straight out of the spike's capture, cut down: the field is empty on
        // `Stop` and complete here, and the one that is stopping is still in
        // its own list.
        let body = r#"{"hook_event_name":"SubagentStop","agent_id":"a1","background_tasks":[
            {"id":"a1","type":"subagent","status":"running"},
            {"id":"a2","type":"subagent","status":"running"},
            {"id":"c9","type":"cron","status":"running"},
            {"id":"a3","type":"subagent","status":"done"}]}"#;
        let Some(HookEvent::SubagentStop { id, live }) = HookEvent::parse("SubagentStop", body)
        else {
            panic!("a subagent stopping")
        };
        assert_eq!(id, "a1");
        // Itself gone, the cron none of our business, the finished one not
        // live.
        assert_eq!(live, Some(vec!["a2".to_string()]));
    }

    #[test]
    fn a_subagent_stopping_without_a_list_says_nothing_about_the_others() {
        let body = r#"{"hook_event_name":"SubagentStop","agent_id":"a1"}"#;
        let Some(HookEvent::SubagentStop { live, .. }) = HookEvent::parse("SubagentStop", body)
        else {
            panic!("a subagent stopping")
        };
        assert_eq!(live, None, "silence is not an empty list");
    }

    #[test]
    fn a_subagent_is_known_by_its_id() {
        let body = r#"{"hook_event_name":"SubagentStart","agent_id":"a558341b1cd8bc362"}"#;
        assert_eq!(
            HookEvent::parse("SubagentStart", body),
            Some(HookEvent::SubagentStart {
                id: "a558341b1cd8bc362".into()
            })
        );
    }

    #[test]
    fn asking_a_question_is_not_working() {
        let body = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion"}"#;
        assert_eq!(
            HookEvent::parse("PreToolUse", body),
            Some(HookEvent::Asking)
        );
        let body = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash"}"#;
        assert_eq!(
            HookEvent::parse("PreToolUse", body),
            Some(HookEvent::Tool {
                name: "Bash".into()
            })
        );
    }

    #[test]
    fn a_notification_is_read_by_what_it_says() {
        let asks = r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#;
        assert_eq!(
            HookEvent::parse("Notification", asks),
            Some(HookEvent::Asking)
        );
        // Unrecognised: ignored rather than guessed at. A dot that stays
        // yellow is a smaller lie than one that goes red for nothing.
        let chatter = r#"{"hook_event_name":"Notification","notification_type":"tip_of_the_day"}"#;
        assert_eq!(HookEvent::parse("Notification", chatter), None);
    }

    #[test]
    fn nonsense_is_not_a_panic() {
        // A body we cannot read still arrived on *our* URL, and the event in
        // the query string is ours rather than the agent's — so it is believed,
        // with nothing in it.
        assert_eq!(
            HookEvent::parse("Stop", "not json at all"),
            Some(HookEvent::Stopped { last_message: None })
        );
        assert_eq!(HookEvent::parse("", ""), None);
        assert_eq!(HookEvent::parse("Unheard-Of", "{}"), None);
    }

    #[test]
    fn a_failure_says_what_kind() {
        let body = r#"{"hook_event_name":"StopFailure","error_kind":"rate_limit"}"#;
        assert_eq!(
            HookEvent::parse("StopFailure", body),
            Some(HookEvent::Failed {
                why: "rate_limit".into()
            })
        );
    }

    #[test]
    fn the_settings_file_asks_for_every_event_over_http() {
        let json = Settings::json("http://127.0.0.1:1/hooks/7", "tok");
        for event in EVENTS {
            assert!(json.contains(&format!(r#""{event}":"#)), "{event} missing");
            assert!(json.contains(&format!("event={event}")), "{event} unrouted");
        }
        assert!(json.contains(r#""type":"http""#));
        assert!(json.contains("Bearer tok"));
        // The one event HTTP hooks refuse, and the one we do not need.
        assert!(!json.contains("SessionStart"));
        // It has to be JSON a machine will take, not just a string we like.
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert!(parsed["hooks"]["Stop"].is_array());
    }
}
