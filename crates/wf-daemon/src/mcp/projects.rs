//! The projects in the list: seeing them, adding, joining and marking.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use wf_core::links;
use wf_core::proto::{Entity, EntityId, Event, Request, Span};
use wf_core::{clock, status};

use super::machines::SOON;
use super::sessions::in_the_middle;
use super::tools::Args;
use super::world::{At, World};
use super::Server;

pub async fn machines(server: &Server) -> Result<Value, String> {
    let world = server.world().await?;
    let up: Vec<Value> = world
        .talks
        .iter()
        .map(|t| json!({"machine": t.label, "projects": t.projects().count()}))
        .collect();
    Ok(json!({"reachable": up, "not_reachable": world.missed}))
}

pub async fn list(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let world = server.world().await?;
    let only = match args.given("machine") {
        Some(name) => Some(server.machine(name).await?.label),
        None => None,
    };
    let archived = args.flag("include_archived") == Some(true);
    let mut listed = Vec::new();
    for at in world.all() {
        let copies = world.copies(at);
        let on = |c: &At| {
            only.as_ref()
                .is_none_or(|m| world.talks[c.talk].label == *m)
        };
        // As the app has it: archived when every copy is.
        let put_away = copies.iter().all(|c| world.project(*c).archived);
        if copies[0] == at && copies.iter().any(on) && (archived || !put_away) {
            listed.push(entry(&world, &copies, put_away));
        }
    }
    Ok(json!({"projects": listed, "not_reachable": world.missed}))
}

/// One project, whichever machines it is on.
fn entry(world: &World, copies: &[At], archived: bool) -> Value {
    let first = world.project(copies[0]);
    let each: Vec<Value> = copies.iter().map(|at| copy(world, *at)).collect();
    let mut entry = json!({"name": first.name, "copies": each});
    for (mark, on) in [
        ("priority", first.priority),
        ("later", first.later),
        ("archived", archived),
        ("muted", first.muted),
        ("in_another_app", first.elsewhere != 0),
    ] {
        if on {
            entry[mark] = json!(true);
        }
    }
    entry
}

fn copy(world: &World, at: At) -> Value {
    let (talk, p) = (&world.talks[at.talk], world.project(at));
    let mut copy = json!({
        "project": world.name(at),
        "machine": talk.label,
        "path": p.path,
        "account": p.account,
    });
    if !p.agent.is_empty() {
        copy["agent"] = json!(p.agent);
    }
    let checkouts: Vec<Value> = talk
        .checkouts()
        .filter(|w| w.project == at.id)
        .map(|w| {
            json!({"checkout": talk.name(w.id), "branch": w.name, "path": w.path,
                   "made_by_workflow": w.ours})
        })
        .collect();
    if !checkouts.is_empty() {
        copy["checkouts"] = json!(checkouts);
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for session in talk.sessions_in(at.id) {
        *counts
            .entry(super::sessions::words(&session.status))
            .or_default() += 1;
    }
    copy["sessions"] = json!(counts);
    copy
}

pub async fn add(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let path = full(args.text("path"))?;
    let agent = args.given("agent").unwrap_or_default().to_string();
    let mut talk = server
        .machine(args.given("machine").unwrap_or("here"))
        .await?;
    // Looked for before anything is added, so a wrong name changes nothing.
    let with = match args.given("join_with") {
        Some(name) => {
            let world = server.world().await?;
            Some(world.name(world.find(name)?))
        }
        None => None,
    };
    // As the daemon spells it, where it can be asked of this disk: a short name
    // or a link is the same folder.
    let spelled = match talk.machine.as_str() {
        "" => crate::projects::tidy(Path::new(path)).unwrap_or_else(|_| path.into()),
        _ => path.into(),
    };
    let there = talk
        .projects()
        .find(|p| crate::projects::same_path(&p.path, &spelled) && p.agent == agent)
        .map(|p| p.id);
    let already = there.is_some();
    let project = match there {
        Some(id) => id,
        None => {
            let request = Request::AddProject {
                path: path.to_string(),
                agent,
            };
            let added = |event: &Event| match event {
                Event::Added { project } => Some(*project),
                _ => None,
            };
            talk.answer(&request, SOON, added).await?
        }
    };
    let name = talk.name(project);
    drop(talk);
    let done = if already {
        "it was in the list already"
    } else {
        "added"
    };
    if let Some(with) = with {
        let joined = join_two(server, &name, &with).await;
        let joined = joined.map_err(|why| format!("{done}, as {name}, but not joined: {why}"))?;
        return Ok(json!({"project": name, "done": done, "copies": joined}));
    }
    let world = server.world().await?;
    let at = world.find(&name)?;
    let mut told = json!({"project": name, "done": done, "copies": copies(&world, at)});
    let alike = alike(&world, at);
    if !alike.is_empty() {
        told["same_name_on_another_machine"] = json!(alike);
        told["note"] =
            json!("not joined with those; use join_projects if they are the same project");
    }
    Ok(told)
}

/// Projects this one looks like a copy of and is not joined with.
fn alike(world: &World, at: At) -> Vec<String> {
    let p = world.project(at);
    let mine: Vec<usize> = world.copies(at).iter().map(|c| c.talk).collect();
    let others = world.all().into_iter().filter(|other| {
        let q = world.project(*other);
        !mine.contains(&other.talk) && q.name.eq_ignore_ascii_case(&p.name) && q.agent == p.agent
    });
    others.map(|other| world.name(other)).collect()
}

fn copies(world: &World, at: At) -> Vec<String> {
    world.copies(at).iter().map(|c| world.name(*c)).collect()
}

/// A path that says where it is by itself: this program's own folder is not
/// one anybody meant.
pub fn full(path: &str) -> Result<&str, String> {
    let drive = path.as_bytes();
    let is_full = path.starts_with(['/', '\\'])
        || (drive.len() > 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':');
    if is_full {
        Ok(path)
    } else {
        Err(format!("{path} has to be a full path"))
    }
}

pub async fn join(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let copies = join_two(server, args.text("project"), args.text("with")).await?;
    Ok(json!({"done": "joined", "copies": copies}))
}

async fn join_two(server: &Server, a: &str, b: &str) -> Result<Vec<String>, String> {
    only_from_the_desktop(server)?;
    let mut world = server.world().await?;
    let (a, b) = (world.find(a)?, world.find(b)?);
    if world.copies(a).contains(&b) {
        return Ok(copies(&world, a));
    }
    // Which copies there are is only known for machines that answered.
    let places = |at: At| {
        let others = world.copies(at).into_iter().filter(|c| *c != at);
        std::iter::once(at)
            .chain(others)
            .map(|c| world.place(c))
            .collect::<Vec<_>>()
    };
    let (pa, pb) = (places(a), places(b));
    let mut links = links::load(&server.links);
    if !links.join(&pa, &pb) {
        return Err(
            "both have a copy on one machine, and a project can only have one on each".into(),
        );
    }
    links::save(&server.links, &links).map_err(|e| format!("it could not be written down: {e}"))?;
    world.regroup(&links);
    if !world.copies(a).contains(&b) {
        return Err("it was written down, but another link there already gets in its way".into());
    }
    Ok(copies(&world, a))
}

pub async fn split(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    only_from_the_desktop(server)?;
    let world = server.world().await?;
    let at = world.find(args.text("project"))?;
    let group: Vec<_> = world.copies(at).iter().map(|c| world.place(*c)).collect();
    if group.len() < 2 {
        return Err("it is not joined with anything".into());
    }
    let mut links = links::load(&server.links);
    links.split(&group);
    links::save(&server.links, &links).map_err(|e| format!("it could not be written down: {e}"))?;
    Ok(json!({"done": "each is listed by itself now", "projects": copies(&world, at)}))
}

pub fn only_from_the_desktop(server: &Server) -> Result<(), String> {
    if server.on_a_box {
        return Err("this takes in other machines, so ask an agent on the desktop for it".into());
    }
    Ok(())
}

pub async fn update(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let mut world = server.world().await?;
    let at = world.find(args.text("project"))?;
    let everywhere = world.copies(at);
    let mut asked: Vec<(At, Request)> = Vec::new();
    for copy in &everywhere {
        let project = copy.id;
        if let Some(on) = args.flag("priority") {
            asked.push((*copy, Request::SetPriority { project, on }));
        }
        if let Some(on) = args.flag("later") {
            asked.push((*copy, Request::SetLater { project, on }));
        }
        if let Some(on) = args.flag("muted") {
            asked.push((
                *copy,
                Request::SetMuted {
                    target: project,
                    on,
                },
            ));
        }
    }
    if let Some(on) = args.flag("in_another_app") {
        let project = at.id;
        asked.push((at, Request::SetElsewhere { project, on }));
    }
    if args.flag("own_checkouts").is_some() || args.given("account").is_some() {
        let one = world.find_copy(args.text("project"))?;
        let project = one.id;
        if let Some(on) = args.flag("own_checkouts") {
            asked.push((one, Request::SetIsolated { project, on }));
        }
        if let Some(account) = args.given("account") {
            let account = (!account.eq_ignore_ascii_case("automatic")).then(|| account.into());
            asked.push((one, Request::SetAccount { project, account }));
        }
    }
    if asked.is_empty() {
        return Err("nothing was said to change".into());
    }
    let mut failed = Vec::new();
    for (at, request) in asked {
        let talk = &mut world.talks[at.talk];
        if let Err(why) = talk.mark(request).await {
            failed.push(format!("{}: {why}", talk.label));
        }
    }
    finished("changed", &world, &everywhere, failed)
}

/// What came of something done to every copy.
fn finished(
    done: &str,
    world: &World,
    copies: &[At],
    failed: Vec<String>,
) -> Result<Value, String> {
    if !failed.is_empty() {
        return Err(format!("not all of it was done: {}", failed.join("; ")));
    }
    let names: Vec<String> = copies.iter().map(|c| world.name(*c)).collect();
    let mut told = json!({"done": done, "copies": names});
    if !world.missed.is_empty() {
        told["not_reachable"] = json!(world.missed);
        told["note"] = json!("a copy on a machine that was not reached is as it was");
    }
    Ok(told)
}

pub async fn place(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let mut world = server.world().await?;
    let at = world.find(args.text("project"))?;
    let place = args.text("where");
    let before = match place.to_lowercase().as_str() {
        "top" | "bottom" => None,
        _ => {
            let other = world.find(place)?;
            // Its copy on the same machine, whichever was named.
            let here = world.copies(other).into_iter().find(|c| c.talk == at.talk);
            Some(here.ok_or("they are on different machines, and each keeps its own order")?)
        }
    };
    if before == Some(at) {
        return Err("that is the same project".into());
    }
    let talk = &mut world.talks[at.talk];
    let mut order: Vec<EntityId> = talk.projects().map(|p| p.id).collect();
    order.retain(|id| *id != at.id);
    let to = match before {
        Some(other) => order.iter().position(|id| *id == other.id).unwrap_or(0),
        None if place.eq_ignore_ascii_case("top") => 0,
        None => order.len(),
    };
    order.insert(to, at.id);
    talk.mark(Request::OrderProjects { order }).await?;
    Ok(json!(
        "moved. Projects with something running are still listed first, and ones for later last"
    ))
}

pub async fn archive(server: &Server, args: &Args<'_>, on: bool) -> Result<Value, String> {
    let mut world = server.world().await?;
    let at = world.find(args.text("project"))?;
    let everywhere = world.copies(at);
    let name = world.project(at).name.clone();
    if on {
        let busy = each_session(&world, &everywhere, in_the_middle);
        if !busy.is_empty() {
            server
                .agreed(
                    format!("Archive the project {name}"),
                    &format!("This ends: {}", some_of(&busy)),
                )
                .await?;
        }
    }
    let mut failed = Vec::new();
    for copy in &everywhere {
        let project = copy.id;
        // Never two on one machine, so each has a connection to itself.
        let talk = &mut world.talks[copy.talk];
        // Already so: nothing changes, and nothing would be said about it.
        if talk.projects().any(|p| p.id == project && p.archived == on) {
            continue;
        }
        let there = |event: &Event| match event {
            Event::Upserted(Entity::Project(p)) => {
                (p.id == project && p.archived == on).then_some(())
            }
            _ => None,
        };
        let request = Request::SetArchived { project, on };
        let mut done = talk.answer(&request, SOON, there).await;
        if done.is_ok() && on {
            // Its conversations follow it, and one that would not go is said last.
            done = talk.linger().await;
        }
        if let Err(why) = done {
            failed.push(format!("{}: {why}", talk.label));
        }
    }
    let done = if on { "archived" } else { "back in the list" };
    finished(done, &world, &everywhere, failed)
}

/// The titles of these copies' sessions that `which` picks out by status.
pub fn each_session(world: &World, copies: &[At], which: fn(&str) -> bool) -> Vec<String> {
    let mut titles = Vec::new();
    for at in copies {
        let sessions = world.talks[at.talk].sessions_in(at.id);
        titles.extend(
            sessions
                .filter(|s| which(&s.status))
                .map(|s| s.name.clone()),
        );
    }
    titles
}

/// A few titles, and how many more: a question has to fit in a window.
pub fn some_of(titles: &[String]) -> String {
    const SHOWN: usize = 4;
    let short = |t: &String| t.chars().take(60).collect::<String>();
    let shown: Vec<String> = titles.iter().take(SHOWN).map(short).collect();
    let mut text = shown.join("; ");
    if titles.len() > SHOWN {
        text += &format!("; and {} more", titles.len() - SHOWN);
    }
    text
}

pub async fn time(server: &Server, args: &Args<'_>) -> Result<Value, String> {
    let today = clock::midnight(clock::now());
    let from = args.given("from").map_or(Ok(today), day)?;
    let last = args.given("to").map_or(Ok(from), day)?;
    if last < from {
        return Err("the last day is before the first".into());
    }
    // The next midnight, by way of its afternoon: a day can have 25 hours.
    let to = clock::midnight(last + clock::DAY + clock::DAY / 2);
    let mut here = server.here().await?;
    let report = here
        .answer(&Request::Time { from, to }, SOON, |event| match event {
            Event::Time(report) if report.from == from => Some(report.clone()),
            _ => None,
        })
        .await?;
    let mut told = json!({"projects": totals(&report.spans)});
    if server.on_a_box {
        told["note"] = json!("only what was done on this machine; the desktop counts them all");
    }
    Ok(told)
}

fn totals(spans: &[Span]) -> Vec<Value> {
    let mut by: BTreeMap<(&str, &str, &str, &str), (u64, u64)> = BTreeMap::new();
    for s in spans {
        let key = (&*s.project, &*s.agent, &*s.account, &*s.ticket);
        let (all, away) = by.entry(key).or_default();
        let long = s.end.saturating_sub(s.start);
        *all += long;
        *away += if s.away { long } else { 0 };
    }
    let mut rows: Vec<_> = by.into_iter().collect();
    rows.sort_by_key(|(_, (all, _))| std::cmp::Reverse(*all));
    rows.into_iter()
        .map(|((project, agent, account, ticket), (all, away))| {
            let mut row = json!({"project": project, "minutes": all.div_ceil(60)});
            for (key, value) in [("agent", agent), ("account", account), ("ticket", ticket)] {
                if !value.is_empty() {
                    row[key] = json!(value);
                }
            }
            if away > 0 {
                row["of_which_in_another_app"] = json!(away.div_ceil(60));
            }
            row
        })
        .collect()
}

/// The moment a day given as `2026-12-22` began here.
fn day(text: &str) -> Result<u64, String> {
    let wrong = || format!("{text} is not a day; write it as YYYY-MM-DD");
    let parts: Vec<u32> = text.split('-').filter_map(|p| p.parse().ok()).collect();
    let [year, month, day] = parts[..] else {
        return Err(wrong());
    };
    let days = clock::days_from_civil(i64::from(year), month, day);
    if days < 0 || clock::civil(days) != (i64::from(year), month, day) {
        return Err(wrong());
    }
    // Noon there, whichever side of it this machine's clock is.
    let noon = days as u64 * clock::DAY + clock::DAY / 2;
    Ok(clock::midnight(
        noon.saturating_add_signed(-clock::offset(noon)),
    ))
}

/// Whether a session is a process that is still there, busy or not.
pub fn is_open(session: &str) -> bool {
    !matches!(
        session,
        status::TERMINATED | status::PAST | status::ELSEWHERE
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_begins_at_midnight_here_and_must_be_one() {
        let at = day("2026-12-22").unwrap();
        assert_eq!(clock::date(at), (2026, 12, 22));
        assert_eq!(clock::time_of_day(at), (0, 0));
        for bad in ["2026-02-30", "today", "2026-12", "22-12-2026-1"] {
            assert!(day(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn time_is_added_up_by_project_and_the_longest_comes_first() {
        let span = |project: &str, start, end, away| Span {
            start,
            end,
            project: project.into(),
            path: String::new(),
            account: "titan".into(),
            ticket: String::new(),
            away,
            agent: String::new(),
        };
        let rows = totals(&[
            span("a", 0, 60, false),
            span("b", 0, 600, true),
            span("a", 100, 160, false),
        ]);
        assert_eq!(rows[0]["project"], "b");
        assert_eq!(rows[0]["of_which_in_another_app"], 10);
        assert_eq!(rows[1]["minutes"], 2);
    }

    #[test]
    fn a_question_names_a_few_and_counts_the_rest() {
        let titles: Vec<String> = (1..=6).map(|n| format!("t{n}")).collect();
        assert_eq!(some_of(&titles), "t1; t2; t3; t4; and 2 more");
    }

    #[test]
    fn a_path_has_to_be_a_full_one() {
        assert!(full("C:/x").is_ok() && full("/home/x").is_ok());
        assert!(full("x/y").is_err() && full("~/x").is_err());
    }
}
