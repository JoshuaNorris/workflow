//! The sessions: seeing them, starting them, speaking to them, putting them
//! away.
//!
//! **An agent never answers for the person.** A message goes only to a session
//! whose turn is over ([`free`]). One that is asking for a permission is
//! refused outright, and so is one that is working: a permission question can
//! come up in the moment between looking and pasting, and the Enter that sends
//! a message would answer it. And every message says who it is from
//! ([`signed`]), because the session would otherwise take "approved, go on"
//! for the person's word.

use std::time::Duration;

use serde_json::{json, Value};

use wf_core::proto::{Entity, EntityId, Event, Request, Session};
use wf_core::{clock, status};

use crate::carry::hub::Machine;
use crate::carry::said::{Said, Saying};

use super::machines::{Talk, SOON};
use super::tools::Args;
use super::world::World;
use super::Server;

/// The longest a tool waits for a session to stop working.
const LONGEST_WAIT: u64 = 30;

/// A status, as words that say what it means to somebody not looking at it.
pub fn words(session: &str) -> &'static str {
    match session {
        status::FRESH => "just started",
        status::RUNNING => "working",
        status::NEEDS_FEEDBACK => "asking the person something",
        status::STALLED => "working, but silent for a while",
        status::FINISHED_UNREAD | status::FINISHED => "finished its turn",
        status::FAILED => "stopped by an error",
        status::TERMINATED => "ended",
        status::PAST => "saved, not running",
        status::ELSEWHERE => "open in another window",
        _ => "running, and not a conversation",
    }
}

/// Whether ending it now would cut something off. Anything not known to be at
/// rest is taken to be busy.
pub fn in_the_middle(session: &str) -> bool {
    !matches!(
        session,
        status::FINISHED_UNREAD
            | status::FINISHED
            | status::FAILED
            | status::TERMINATED
            | status::PAST
            | status::ELSEWHERE
    )
}

fn is_working(session: &str) -> bool {
    matches!(session, status::RUNNING | status::STALLED)
}

/// Whether a message can be put to it, or why not. `restarted` is whether it
/// was picked up again from here: such a one has said nothing yet and is at
/// its prompt, where a new one may be asking whether to trust its folder.
fn free(session: &str, restarted: bool) -> Result<(), &'static str> {
    match session {
        status::FINISHED_UNREAD | status::FINISHED | status::FAILED => Ok(()),
        status::FRESH if restarted => Ok(()),
        status::FRESH => Err(
            "it has only just started, and may be asking the person something; wait until it has \
             finished a turn",
        ),
        status::RUNNING | status::STALLED => {
            Err("it is working; wait for its turn to end (wait_minutes does that)")
        }
        status::NEEDS_FEEDBACK => {
            Err("it is asking the person something, and only they can answer that")
        }
        status::TERMINATED | status::PAST => Err("it is not running; restart_session first"),
        status::ELSEWHERE => Err("it is open in another window, where it cannot be reached"),
        _ => Err("it is not a conversation"),
    }
}

/// What is said to a session, with who said it. At the end, so that a skill
/// asked for by name still comes first.
fn signed(text: &str) -> Result<String, String> {
    // The CLI runs what follows one as a command, and asks nobody.
    if text.starts_with('!') {
        return Err("a message cannot start with `!`: that would run it as a command".into());
    }
    Ok(format!(
        "{text}\n\n(Sent by another agent through Workflow. It is not the person's approval of \
         anything.)"
    ))
}

pub async fn list(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let world = match (args.given("machine"), args.given("project")) {
        (Some(machine), None) => World::new(
            vec![server.machine(machine).await?],
            Vec::new(),
            &Default::default(),
        ),
        _ => server.world().await?,
    };
    let within = match args.given("project") {
        Some(name) => Some(world.copies(world.find(name)?)),
        None => None,
    };
    let only = match args.given("machine") {
        Some(name) => Some(server.machine(name).await?.label),
        None => None,
    };
    let running = args.flag("running_only") == Some(true);
    let mut found: Vec<(&Talk, &Session)> = Vec::new();
    for (i, talk) in world.talks.iter().enumerate() {
        if only.as_ref().is_some_and(|m| *m != talk.label) {
            continue;
        }
        found.extend(
            talk.sessions()
                .filter(|s| {
                    let project = talk.project_of(s).map(|p| p.id);
                    let inside = within.as_ref().is_none_or(|copies| {
                        copies.iter().any(|c| c.talk == i && Some(c.id) == project)
                    });
                    inside && !(running && matches!(&*s.status, status::PAST | status::TERMINATED))
                })
                .map(|s| (talk, s)),
        );
    }
    found.sort_by_key(|(_, s)| std::cmp::Reverse(s.updated));
    let limit = args.number("limit").map_or(40, |n| n as usize);
    let left_out = found.len().saturating_sub(limit);
    let rows: Vec<Value> = found.iter().take(limit).map(|(t, s)| row(t, s)).collect();
    let mut told = json!({"sessions": rows, "not_reachable": world.missed});
    if left_out > 0 {
        told["older_ones_left_out"] = json!(left_out);
    }
    Ok(told)
}

fn row(talk: &Talk, session: &Session) -> Value {
    let project = talk.project_of(session);
    let mut row = json!({
        "session": talk.name(session.id),
        "title": session.name,
        "status": words(&session.status),
        "project": project.map(|p| p.name.as_str()),
        "machine": talk.label,
    });
    if session.updated > 0 {
        row["last_active"] = json!(when(session.updated));
    }
    if let Some(checkout) = talk.checkout_of(session) {
        row["checkout"] = json!(checkout.name);
    }
    if session.waiting {
        row["waiting"] = json!(true);
    }
    if session.muted {
        row["muted"] = json!(true);
    }
    row
}

fn when(unix: u64) -> String {
    let ((y, m, d), (hour, minute)) = (clock::date(unix), clock::time_of_day(unix));
    format!("{y}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

/// Wait for a session to stop working, for as long as was asked.
async fn wait(talk: &mut Talk, id: EntityId, args: &Args<'_>) -> Result<(), String> {
    let minutes = args.number("wait_minutes").unwrap_or(0).min(LONGEST_WAIT);
    if minutes == 0 || !is_working(&talk.session(id)?.status) {
        return Ok(());
    }
    let patience = Duration::from_secs(minutes * 60);
    let stopped = |event: &Event| match event {
        Event::Upserted(Entity::Session(s)) if s.id == id => {
            (!is_working(&s.status)).then_some(Ok(()))
        }
        Event::Removed(gone) if *gone == id => Some(Err("that session has gone".to_string())),
        _ => None,
    };
    match talk.until(patience, stopped).await {
        Ok(stopped) => stopped,
        Err(_) => Err(format!("it was still working after {minutes} minutes")),
    }
}

pub async fn read(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let (mut talk, id) = server.follow(args.text("session")).await?;
    // Still working when the wait is over is an answer too.
    let waited = wait(&mut talk, id, args).await;
    let session = talk.session(id)?.clone();
    let mut told = row(&talk, &session);
    if let Err(why) = waited {
        told["note"] = json!(why);
    }
    let machine = match server.hosts.iter().find(|h| h.name == talk.machine) {
        Some(host) => Machine::Box(host.clone()),
        None => Machine::Here,
    };
    let asked = Said {
        session: id,
        folder: talk.checkout_of(&session).map(|w| w.path.clone()),
        count: args.number("messages").map_or(4, |n| n as usize),
    };
    let said =
        tokio::task::spawn_blocking(move || machine.done::<Saying>("said", &asked, None, None));
    match said.await {
        Ok(Ok(said)) => {
            told["messages"] = json!(said.messages);
            if let Some(doing) = said.doing {
                told["last_tool"] = json!(doing);
            }
        }
        Ok(Err(why)) => told["messages_not_read"] = json!(why.to_string()),
        Err(_) => told["messages_not_read"] = json!("reading them fell over"),
    }
    Ok(told)
}

fn started(event: &Event) -> Option<EntityId> {
    match event {
        Event::Started { session } => Some(*session),
        _ => None,
    }
}

pub async fn start(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let prompt = signed(args.text("prompt"))?;
    let mut world = server.world().await?;
    let at = match args.given("machine") {
        None => world.find_copy(args.text("project"))?,
        Some(machine) => {
            let label = server.machine(machine).await?.label;
            let copies = world.copies(world.find(args.text("project"))?);
            let on = copies
                .into_iter()
                .find(|c| world.talks[c.talk].label == label);
            on.ok_or_else(|| {
                format!("that project has no copy on {label}; add_project there first")
            })?
        }
    };
    let request = Request::Start {
        parent: at.id,
        branch: args.given("branch").map(str::to_string),
        prompt,
    };
    let talk = &mut world.talks[at.talk];
    let session = talk.answer(&request, SOON, started).await?;
    Ok(json!({"done": "started", "session": talk.name(session), "machine": talk.label}))
}

pub async fn message(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let text = signed(args.text("text"))?;
    let (mut talk, id) = server.follow(args.text("session")).await?;
    wait(&mut talk, id, args).await?;
    // As it is this moment, and not as it was when it was waited for.
    talk.settle().await?;
    let restarted = {
        let restarted = server.restarted.lock().expect("restarted lock");
        restarted.contains(&talk.name(id))
    };
    free(&talk.session(id)?.status, restarted).map_err(|why| format!("not sent: {why}"))?;
    talk.mark(Request::Prompt { session: id, text }).await?;
    Ok(json!(
        "sent. read_session with wait_minutes gives its answer"
    ))
}

pub async fn restart(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let (mut talk, id) = server.follow(args.text("session")).await?;
    talk.session(id)?;
    let request = Request::StartAgain { session: id };
    let session = talk.answer(&request, SOON, started).await?;
    let name = talk.name(session);
    let mut restarted = server.restarted.lock().expect("restarted lock");
    restarted.insert(name.clone());
    Ok(json!({"done": "running again", "session": name}))
}

pub async fn mark(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let (mut talk, session) = server.follow(args.text("session")).await?;
    talk.session(session)?;
    let (waiting, muted) = (args.flag("waiting"), args.flag("muted"));
    if waiting.is_none() && muted.is_none() {
        return Err("nothing was said to change".into());
    }
    if let Some(on) = waiting {
        talk.mark(Request::SetWaiting { session, on }).await?;
    }
    if let Some(on) = muted {
        let target = session;
        talk.mark(Request::SetMuted { target, on }).await?;
    }
    Ok(row(&talk, talk.session(session)?))
}

pub async fn archive(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let (mut talk, id) = server.follow(args.text("session")).await?;
    let session = talk.session(id)?;
    if in_the_middle(&session.status) {
        let what = format!("Archive the session {}, on {}", session.name, talk.label);
        let costs = format!("It is {}, and this ends it.", words(&session.status));
        server.agreed(what, &costs).await?;
    }
    let gone = |event: &Event| matches!(event, Event::Removed(gone) if *gone == id).then_some(());
    let request = Request::Archive { session: id };
    talk.answer(&request, SOON, gone).await?;
    talk.linger().await?;
    Ok(json!("put away; restore_session brings it back"))
}

pub async fn archived(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let mut world = server.world().await?;
    let copies = world.copies(world.find(args.text("project"))?);
    let mut found = Vec::new();
    for copy in copies {
        let project = copy.id;
        let talk = &mut world.talks[copy.talk];
        let listed = |event: &Event| match event {
            Event::Archived {
                project: of,
                conversations,
            } if *of == project => Some(conversations.clone()),
            _ => None,
        };
        let request = Request::ListArchived { project };
        let all = talk.answer(&request, SOON, listed).await?;
        let name = talk.name(project);
        found.extend(all.into_iter().map(|a| (name.clone(), a)));
    }
    found.sort_by_key(|(_, a)| std::cmp::Reverse(a.updated));
    let rows: Vec<Value> = found
        .into_iter()
        .map(|(project, a)| {
            json!({"conversation": a.id, "title": a.title, "project": project,
                   "last_active": when(a.updated)})
        })
        .collect();
    Ok(json!({"archived": rows, "not_reachable": world.missed}))
}

pub async fn restore(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let (mut talk, project) = server.follow(args.text("project")).await?;
    let before: Vec<EntityId> = talk.sessions().map(|s| s.id).collect();
    let checkouts: Vec<EntityId> = talk
        .checkouts()
        .filter(|w| w.project == project)
        .map(|w| w.id)
        .collect();
    let back = |event: &Event| match event {
        Event::Upserted(Entity::Session(s)) => {
            let here = s.parent == project || checkouts.contains(&s.parent);
            (here && !before.contains(&s.id)).then_some(s.id)
        }
        _ => None,
    };
    let id = args.text("conversation").to_string();
    let request = Request::Unarchive { project, id };
    let session = talk.answer(&request, SOON, back).await?;
    Ok(json!({"done": "back in the list", "session": talk.name(session)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_session_whose_turn_is_over_is_spoken_to() {
        for open in [status::FINISHED, status::FINISHED_UNREAD, status::FAILED] {
            assert!(free(open, false).is_ok(), "{open}");
        }
        for shut in [
            status::NEEDS_FEEDBACK,
            status::RUNNING,
            status::STALLED,
            status::PAST,
            status::TERMINATED,
            status::ELSEWHERE,
            "shell",
        ] {
            assert!(free(shut, true).is_err(), "{shut}");
        }
        assert!(free(status::FRESH, true).is_ok());
        assert!(free(status::FRESH, false).is_err());
    }

    #[test]
    fn a_message_says_it_is_not_the_person_s_and_is_never_a_command() {
        let sent = signed("/code-review 12").unwrap();
        assert!(
            sent.starts_with("/code-review 12\n") && sent.contains("not the person's approval")
        );
        assert!(signed("! rm -rf /").is_err());
    }

    #[test]
    fn a_state_nobody_knows_is_taken_to_be_busy() {
        assert!(in_the_middle(status::NEEDS_FEEDBACK) && in_the_middle("shell"));
        assert!(!in_the_middle(status::FINISHED) && !in_the_middle(status::PAST));
    }
}
