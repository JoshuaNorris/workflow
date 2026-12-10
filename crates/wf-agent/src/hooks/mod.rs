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
//!   session's status. It is in [`listen`], with the HTTP reading and the
//!   payload recorder a live run leaves its evidence in; this file is the
//!   vocabulary, which is the part that has to be right.
//!
//! `SessionStart` is not asked for. HTTP hooks are not supported for it
//! (verified), and minting our own session id (L4 D3) means we never needed it.
//!
//! **Which build all of this was read off, and what goes quiet if it has
//! changed, is in [`crate::known`]** — one table rather than a comment per
//! fact (T22). The vocabulary below is the largest entry in it.

use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub mod listen;

pub use listen::{HookServer, Hooks};

/// The events we ask for, and why each one is worth a row in the file:
/// what starts a turn, what a turn is doing, what stops it, what a subagent is
/// up to — the last pair being the spike's finding and the reason a green dot
/// can be trusted at all — and **what is waiting on a person, and what stops
/// waiting**.
///
/// That last pair is T20's. The red dot was built out of `PermissionRequest`
/// and `Notification` alone, read from the documentation, and neither had ever
/// fired anywhere: every test was headless with no prompts. Reading the CLI
/// itself (v2.1.282) turned up two more that belong here on the same argument:
///
/// * **`PermissionDenied`** — the other end of a permission. Saying *yes*
///   produces a `PostToolUse`, so the row goes back to yellow on its own;
///   saying *no* produced nothing we listened for, so the row stayed red over
///   a question that had been answered until the agent happened to do
///   something else.
/// * **`Elicitation` / `ElicitationResult`** — an MCP server asking the person
///   a question of its own. It blocks the turn exactly as a permission does
///   and was invisible here.
///
/// **`SessionEnd` is deliberately not here** (2026-12-09). It used to be, and
/// it marked the row dead for good. From 2.1.341 a `--resume` carries on under
/// a *new* session id, and every session a move relaunched on another machine
/// was shown as terminated from the moment it started, while the agent behind
/// it went on working and its hooks went on being accepted. Only a
/// `SessionEnd` could have done that (the payload itself was not captured),
/// and the documentation lists `clear` among its reasons too. The one thing
/// that says a session is over is its process exiting, and the daemon hears
/// that without asking the agent.
pub const EVENTS: &[&str] = &[
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "PermissionRequest",
    "PermissionDenied",
    "Elicitation",
    "ElicitationResult",
    "Notification",
    "SubagentStart",
    "SubagentStop",
    "Stop",
    "StopFailure",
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
    /// It wants a person: a permission, a question it asked, an idle prompt,
    /// an MCP server elicitation.
    Asking,
    /// A person dealt with whatever was waiting for them. Saying *yes* to a
    /// permission never arrives this way — that is a `PostToolUse`, because
    /// the tool then runs — so this is the *other* answers: a permission
    /// refused, an elicitation answered or dismissed. Without it a red row
    /// stayed red after the question had been dealt with.
    Answered,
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
            "PermissionRequest" | "Elicitation" => Some(HookEvent::Asking),
            "PermissionDenied" | "ElicitationResult" => Some(HookEvent::Answered),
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
            _ => None,
        }
    }
}

/// The `notification_type`s that mean a person is being waited on.
///
/// **Taken out of the CLI rather than out of the documentation** (T20,
/// v2.1.282). The plan named three and had seen none of them: `permission_prompt`
/// and `idle_prompt` are real, `agent_needs_input` is real, and
/// `worker_permission_prompt` — a *subagent* asking — was missed entirely,
/// which is the one that matters most, since a subagent's question is the one
/// nobody is looking at.
const ASKS: &[&str] = &[
    "permission_prompt",
    "worker_permission_prompt",
    "idle_prompt",
    "agent_needs_input",
];

/// And the ones that do not, named rather than left to a substring rule.
///
/// The old rule matched the bare word `permission`, which would have reddened
/// a row for a hypothetical `permission_granted` as readily as for a question.
/// Two here are judgement calls rather than obvious:
///
/// * **`agent_completed`** is good news, and good news is a `Stop`. A row that
///   went red on finishing would erase the one signal this product is for.
/// * **`push_notification`** is the agent deliberately pinging you, and it is
///   tempting. It is left out because it can arrive mid-turn, and a row that
///   says "wants you" while the agent is still working is the wrong kind of
///   wrong: a missed red dot stays yellow, a wrong one is a lie.
const DOES_NOT_ASK: &[&str] = &[
    "agent_completed",
    "auth_success",
    "push_notification",
    "computer_use_exit",
    "elicitation_response",
    "elicitation_complete",
];

/// Whether a `Notification` is one that wants a human.
///
/// The named sets decide. Anything else falls back to what the notice *says* —
/// in phrases rather than in bare words, so that a type we have never seen has
/// to look like a question rather than merely mention one. A notification we
/// still cannot place is ignored, which is the safe direction.
///
/// **And it is said out loud** (T22). A type neither list holds is the CLI
/// having moved past the build the lists were read off, and it is the one
/// version drift this app can catch at the moment it bites rather than by
/// comparing numbers. [`crate::known::surprised_by`] puts it in the daemon's
/// log once per distinct value; the fallback then decides as it always did.
fn wants_a_person(payload: &Payload) -> bool {
    let kind = payload
        .notification_type
        .clone()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if ASKS.contains(&kind.as_str()) {
        return true;
    }
    if DOES_NOT_ASK.contains(&kind.as_str()) {
        return false;
    }
    if !kind.is_empty() {
        crate::known::surprised_by("notification_type", &kind);
    }
    let said = if kind.is_empty() {
        payload.message.clone().unwrap_or_default()
    } else {
        kind
    }
    .to_ascii_lowercase();
    [
        "permission_prompt",
        "permission to",
        "needs_input",
        "needs input",
        "needs your",
        "waiting for you",
        "waiting for your",
        "idle_prompt",
    ]
    .iter()
    .any(|phrase| said.contains(phrase))
}

/// The per-session settings file.
pub struct Settings;

impl Settings {
    /// Write the hooks for one agent into `dir`, and answer with the path to
    /// pass as `--settings`.
    ///
    /// A file rather than an inline JSON string: a large blob on a Windows
    /// command line is a quoting hazard for no benefit.
    ///
    /// **It is also the one file in our tree that is a credential** — the
    /// token below is written into it thirteen times — so it gets both halves
    /// of the boundary (T38): a directory nobody else may enter, and a mode of
    /// its own, because a mode is all that is left once something holds the
    /// path. Until 2026-09-30 it had neither on Linux and was `0644` in a
    /// `0755` directory, which is to say readable by every account on the
    /// machine.
    pub fn write(dir: &Path, agent: u64, url: &str, token: &str) -> io::Result<PathBuf> {
        use std::io::Write;

        wf_core::dirs::private_dir(dir)?;
        let path = dir.join(format!("hooks-{agent}.json"));
        let mut file = wf_core::dirs::private_file(&path)?;
        file.write_all(Self::json(url, token).as_bytes())?;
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

    fn notification(kind: &str) -> Option<HookEvent> {
        HookEvent::parse(
            "Notification",
            &format!(r#"{{"hook_event_name":"Notification","notification_type":"{kind}"}}"#),
        )
    }

    #[test]
    fn every_notification_the_cli_can_send_is_placed() {
        // The full set, read out of v2.1.282 rather than out of the docs
        // (T20). Every one of these is decided by name; none of them reaches
        // the fallback.
        for asks in ASKS {
            assert_eq!(notification(asks), Some(HookEvent::Asking), "{asks}");
        }
        for quiet in DOES_NOT_ASK {
            assert_eq!(notification(quiet), None, "{quiet}");
        }
        // And the two that are easiest to get wrong, said outright: finishing
        // is not a question, and a subagent's question is.
        assert_eq!(notification("agent_completed"), None);
        assert_eq!(
            notification("worker_permission_prompt"),
            Some(HookEvent::Asking)
        );
    }

    #[test]
    fn a_type_nobody_has_seen_has_to_look_like_a_question() {
        // Unrecognised: read by what it says, and ignored if that is not a
        // question. A dot that stays yellow is a smaller lie than one that
        // goes red for nothing.
        assert_eq!(notification("tip_of_the_day"), None);
        // The old rule matched the bare word `permission`, so this would have
        // reddened a row for something being *granted*.
        assert_eq!(notification("permission_granted"), None);
        assert_eq!(
            notification("mcp_permission_prompt"),
            Some(HookEvent::Asking)
        );
        // No type at all: what the notice says, in phrases.
        let by_message = r#"{"hook_event_name":"Notification","message":"Claude needs your permission to use Bash"}"#;
        assert_eq!(
            HookEvent::parse("Notification", by_message),
            Some(HookEvent::Asking)
        );
        let chatter = r#"{"hook_event_name":"Notification","message":"Claude finished the thing"}"#;
        assert_eq!(HookEvent::parse("Notification", chatter), None);
    }

    #[test]
    fn the_other_end_of_a_question_arrives_too() {
        // Saying yes is a `PostToolUse`; saying no was nothing at all until
        // T20 (v2.1.282 sends `PermissionDenied`, and the plan never asked for
        // it), so a refused permission left the row red over a question that
        // had been answered.
        let denied =
            r#"{"hook_event_name":"PermissionDenied","tool_name":"Bash","reason":"user_refused"}"#;
        assert_eq!(
            HookEvent::parse("PermissionDenied", denied),
            Some(HookEvent::Answered)
        );
        // An MCP server's own question blocks a turn the same way a permission
        // does, and was invisible here.
        let asked = r#"{"hook_event_name":"Elicitation","mcp_server_name":"linear","message":"Which team?"}"#;
        assert_eq!(
            HookEvent::parse("Elicitation", asked),
            Some(HookEvent::Asking)
        );
        let answered = r#"{"hook_event_name":"ElicitationResult","mcp_server_name":"linear","action":"decline"}"#;
        assert_eq!(
            HookEvent::parse("ElicitationResult", answered),
            Some(HookEvent::Answered)
        );
    }

    #[test]
    fn a_session_ending_is_not_ours_to_believe() {
        // A resume or a `/clear` can end a session whose process carries on.
        // Asked for or not, it must not reach the status machine.
        let body = r#"{"session_id":"s","hook_event_name":"SessionEnd","reason":"resume"}"#;
        assert_eq!(HookEvent::parse("SessionEnd", body), None);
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
        // And the one that lies: a resume or a `/clear` ends a session whose
        // process carries on. Only the process exiting says it is over.
        assert!(!json.contains("SessionEnd"));
        // It has to be JSON a machine will take, not just a string we like.
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert!(parsed["hooks"]["Stop"].is_array());
    }

    /// T38, at the file it is actually about. Windows has no mode to read and
    /// the ACL it inherits has already said this.
    #[cfg(unix)]
    #[test]
    fn the_token_is_written_where_no_other_account_can_read_it() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("wf-hooks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = Settings::write(&dir, 7, "http://127.0.0.1:1/hooks/7", "tok")
            .expect("the settings file");
        let mode = |p: &Path| {
            std::fs::metadata(p)
                .expect("it is there")
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode(&dir), 0o700, "the directory is the boundary");
        assert_eq!(mode(&path), 0o600, "and the token has one of its own");
        assert!(std::fs::read_to_string(&path)
            .expect("the file")
            .contains("Bearer tok"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
