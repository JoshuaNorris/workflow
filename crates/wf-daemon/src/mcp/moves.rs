//! What takes something off a list, a disk or a machine: removing a project,
//! deleting a checkout, moving a folder and moving a session.

use std::time::Duration;

use serde_json::{json, Value};

use wf_core::links;
use wf_core::proto::{Carry, Event, Request};

use super::machines::SOON;
use super::projects::{each_session, full, is_open, only_from_the_desktop, some_of};
use super::sessions::{in_the_middle, words};
use super::tools::Args;
use super::Server;

/// A folder goes at once unless it has to be copied to another disk.
const FOLDER: Duration = Duration::from_secs(10 * 60);
/// A session's work can be large, and a box slow.
const SESSION: Duration = Duration::from_secs(30 * 60);

pub async fn folder(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let to = full(args.text("to"))?.to_string();
    let mut world = server.world().await?;
    let at = world.find_copy(args.text("project"))?;
    let was = world.place(at);
    let project = at.id;
    let talk = &mut world.talks[at.talk];
    let moved = |event: &Event| {
        matches!(event, Event::Moved { project: moved } if *moved == project).then_some(())
    };
    let request = Request::MoveProject { project, to };
    talk.answer(&request, FOLDER, moved).await?;
    talk.settle().await?;
    // A link names a copy by its folder, so the links move with it.
    let now = world.place(at);
    let mut links = links::load(&server.links);
    if links.moved(&was, &now) {
        links::save(&server.links, &links)
            .map_err(|e| format!("moved, but what it was joined with is lost: {e}"))?;
    }
    Ok(json!({"done": "moved", "project": world.name(at), "path": now.path}))
}

pub async fn remove(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let put_away = args.flag("delete_checkouts") == Some(true);
    let mut world = server.world().await?;
    let at = world.find_copy(args.text("project"))?;
    let open = each_session(&world, &[at], is_open);
    let name = world.project(at).name.clone();
    let project = at.id;
    let talk = &mut world.talks[at.talk];
    let ours: Vec<String> = talk
        .checkouts()
        .filter(|w| w.project == project && w.ours)
        .map(|w| w.name.clone())
        .collect();
    let mut costs = Vec::new();
    if !open.is_empty() {
        costs.push(format!("This ends: {}.", some_of(&open)));
    }
    if put_away && !ours.is_empty() {
        costs.push(format!(
            "This deletes the working copies: {}.",
            some_of(&ours)
        ));
    }
    if !costs.is_empty() {
        let what = format!("Take the project {name} off the list on {}", talk.label);
        server.agreed(what, &costs.join(" ")).await?;
    }
    let gone =
        |event: &Event| matches!(event, Event::Removed(gone) if *gone == project).then_some(());
    let request = Request::Forget { project, put_away };
    // Its checkouts go first, and one with a lot in it takes a while.
    talk.answer(&request, FOLDER, gone).await?;
    talk.linger().await?;
    let mut told = json!({"done": "off the list; add_project puts it back"});
    if !put_away && !ours.is_empty() {
        told["note"] = json!(format!(
            "its working copies are still on disk, and Workflow will no longer delete them: {}",
            ours.join(", ")
        ));
    }
    Ok(told)
}

pub async fn delete_checkout(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let (mut talk, worktree) = server.follow(args.text("checkout")).await?;
    let row = talk.checkouts().find(|w| w.id == worktree);
    let row = row.ok_or("there is no such checkout; list_projects gives them")?;
    if !row.ours {
        return Err("Workflow did not make that checkout, so it will not delete it".into());
    }
    let what = format!("Delete the working copy {} on {}", row.path, talk.label);
    let open: Vec<String> = talk
        .sessions()
        .filter(|s| s.parent == worktree && is_open(&s.status))
        .map(|s| s.name.clone())
        .collect();
    let mut costs = "Anything in it that was not saved to its branch may be lost.".to_string();
    if !open.is_empty() {
        costs += &format!(" This ends: {}.", some_of(&open));
    }
    server.agreed(what, &costs).await?;
    let gone =
        |event: &Event| matches!(event, Event::Removed(gone) if *gone == worktree).then_some(());
    talk.answer(&Request::Reclaim { worktree }, FOLDER, gone)
        .await?;
    Ok(json!("deleted"))
}

pub async fn session(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    only_from_the_desktop(server)?;
    let (from, id) = server.follow(args.text("session")).await?;
    let to = server.machine(args.text("machine")).await?;
    if from.label == to.label {
        return Err("it is on that machine already".into());
    }
    let session = from.session(id)?;
    let project = from
        .projects()
        .find(|p| p.id == session.parent)
        .ok_or("it runs in a checkout of its own, and only one in the project's folder can move")?;
    if words(&session.status).starts_with("working") {
        return Err("it is working; let it finish its turn, then move it".into());
    }
    let mut world = server.world().await?;
    let at = world.find(&from.name(project.id))?;
    let copies = world.copies(at);
    let there = copies
        .into_iter()
        .find(|c| world.talks[c.talk].label == to.label);
    let there = there.ok_or_else(|| {
        format!(
            "{} has no copy of that project; add_project there first",
            to.label
        )
    })?;
    if in_the_middle(&session.status) {
        let what = format!("Move the session {} to {}", session.name, to.label);
        let costs = format!(
            "It is {}, and this ends it where it is.",
            words(&session.status)
        );
        server.agreed(what, &costs).await?;
    }
    let carry = Carry {
        from: world.place(at),
        session: id,
        to: world.place(there),
    };
    // This machine's daemon does the carrying, whichever two it is between.
    let hub = world.talks.iter_mut().find(|t| t.machine.is_empty());
    let hub = hub.ok_or("Workflow is not running on this machine; open the app")?;
    let done = hub
        .answer(&Request::Carry(carry), SESSION, |event| match event {
            Event::Carried(done) => Some(done.clone()),
            _ => None,
        })
        .await?;
    drop(world);
    // Its new reference, so that it can be gone on with.
    let title = session.name.clone();
    let mut to = server.machine(&to.label).await?;
    let is_it = |s: &wf_core::proto::Session| s.parent == there.id && s.name == title;
    let mut now = to.sessions().find(|s| is_it(s)).map(|s| to.name(s.id));
    if now.is_none() {
        let came = |event: &Event| match event {
            Event::Upserted(wf_core::proto::Entity::Session(s)) if is_it(s) => Some(s.id),
            _ => None,
        };
        now = to.until(SOON / 4, came).await.ok().map(|id| to.name(id));
    }
    Ok(json!({"done": "moved", "session": now, "did_not_go_with_it": done.left}))
}
