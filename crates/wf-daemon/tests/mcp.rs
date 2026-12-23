//! The tools an agent is given, against a real daemon (M3.31).
//!
//! The person's yes is a closure here, so that what is asked about, and what
//! happens on a no, can be watched without a window.

mod harness;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::timeout;

use harness::{quiet_shell, report, start, start_in, the_project, Client, Started, PATIENCE};
use wf_core::links::{Links, Place};
use wf_core::proto::{Entity, Request};
use wf_core::status;
use wf_daemon::mcp::machines::Talk;
use wf_daemon::mcp::world::World;
use wf_daemon::mcp::{hear, tools, Server};

/// A server for this daemon, and what the person was asked. They say `yes`.
fn server(at: &Started, yes: bool) -> (Server, Arc<Mutex<Vec<String>>>) {
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let heard = Arc::clone(&asked);
    let server = Server {
        address: at.name.clone(),
        hosts: Vec::new(),
        links: at.state.join("links.json"),
        on_a_box: false,
        approver: Arc::new(move |ask| {
            let mut heard = heard.lock().unwrap();
            heard.push(format!("{} {}", ask.what, ask.costs));
            Ok(yes)
        }),
        restarted: Mutex::new(BTreeSet::new()),
    };
    (server, asked)
}

async fn call(server: &Server, tool: &str, args: Value) -> Result<Value, String> {
    timeout(PATIENCE * 2, tools::call(server, tool, &args))
        .await
        .unwrap_or_else(|_| panic!("{tool} did not come back"))
}

fn folder(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wf-mcp-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn a_project_is_added_marked_placed_and_removed() {
    let at = start("mcp-projects").await;
    let (server, asked) = server(&at, false);
    let dir = folder("added");
    let path = dir.display().to_string();

    let added = call(&server, "add_project", json!({ "path": path }))
        .await
        .unwrap();
    let name = added["project"].as_str().unwrap().to_string();
    assert!(name.starts_with("here#"), "{added}");
    // Spelled another way, as a short name on Windows is.
    let path = dir.join("..").join(dir.file_name().unwrap());
    let path = path.display().to_string();
    let again = call(&server, "add_project", json!({ "path": path }))
        .await
        .unwrap();
    assert_eq!(
        again["project"],
        name.as_str(),
        "the same one, not an error"
    );

    let marks = json!({"project": name, "priority": true, "muted": true});
    call(&server, "update_project", marks).await.unwrap();
    call(
        &server,
        "place_project",
        json!({"project": name, "where": "top"}),
    )
    .await
    .unwrap();
    let listed = call(&server, "list_projects", json!({})).await.unwrap();
    let first = &listed["projects"][0];
    assert_eq!(first["copies"][0]["project"], name.as_str(), "{listed}");
    assert_eq!(
        (&first["priority"], &first["muted"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(first.get("later"), None);

    let bad = json!({"project": name, "account": "nobody-has-this"});
    assert!(call(&server, "update_project", bad).await.is_err());

    // Nothing is open in it, so nobody is asked.
    call(&server, "remove_project", json!({ "project": name }))
        .await
        .unwrap();
    assert!(asked.lock().unwrap().is_empty());
    assert!(dir.is_dir(), "its files stay");
    assert!(call(
        &server,
        "update_project",
        json!({"project": name, "later": true})
    )
    .await
    .is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn nothing_running_is_ended_without_a_yes() {
    let at = start("mcp-ending").await;
    let mut client = Client::connect(&at.name).await;
    report(&at, "UserPromptSubmit", r#"{"prompt":"go"}"#).await;
    client.until_status(at.session, status::RUNNING).await;

    let (server, asked) = server(&at, false);
    let project = format!("here#{}", the_project(&at.daemon).0);
    let session = format!("here#{}", at.session.0);
    for (tool, args) in [
        ("archive_session", json!({ "session": session })),
        ("archive_project", json!({ "project": project })),
        ("remove_project", json!({ "project": project })),
    ] {
        let said = call(&server, tool, args).await;
        assert!(
            said.as_ref().is_err_and(|e| e.contains("said no")),
            "{tool}: {said:?}"
        );
    }
    assert_eq!(asked.lock().unwrap().len(), 3);
    let there = at.daemon.session(at.session).expect("still there");
    assert!(there.exit().is_none(), "and still running");
}

#[tokio::test]
async fn a_finished_session_is_put_away_without_asking() {
    let at = start("mcp-archive").await;
    let mut client = Client::connect(&at.name).await;
    report(&at, "UserPromptSubmit", r#"{"prompt":"go"}"#).await;
    report(&at, "Stop", "{}").await;
    client
        .until_status(at.session, status::FINISHED_UNREAD)
        .await;

    let (server, asked) = server(&at, false);
    let session = format!("here#{}", at.session.0);
    call(&server, "archive_session", json!({ "session": session }))
        .await
        .unwrap();
    assert!(asked.lock().unwrap().is_empty());
    let left = call(&server, "list_sessions", json!({})).await.unwrap();
    assert_eq!(left["sessions"], json!([]));
}

#[tokio::test]
async fn a_checkout_is_deleted_only_with_a_yes() {
    let repo = harness::a_repository("mcp-checkout");
    let at = start_in("mcp-checkout", &repo, quiet_shell()).await;
    let project = the_project(&at.daemon);
    at.daemon
        .start_agent_with(&quiet_shell(), project, Some("side".into()), "x".into())
        .expect("a session in a checkout of its own");
    let (id, path, _) = harness::worktrees(&at.daemon)
        .into_iter()
        .find(|(_, _, ours)| *ours)
        .expect("a checkout");
    let checkout = json!({"checkout": format!("here#{}", id.0)});

    let (no, _) = server(&at, false);
    assert!(call(&no, "delete_checkout", checkout.clone())
        .await
        .is_err());
    assert!(std::path::Path::new(&path).is_dir());

    let (yes, asked) = server(&at, true);
    call(&yes, "delete_checkout", checkout).await.unwrap();
    assert!(!std::path::Path::new(&path).exists());
    assert!(asked.lock().unwrap()[0].contains("This ends"), "{asked:?}");
}

#[tokio::test]
async fn a_session_asking_its_person_something_is_not_answered() {
    let at = start("mcp-message").await;
    let mut client = Client::connect(&at.name).await;
    let (server, _) = server(&at, true);
    let to = json!({"session": format!("here#{}", at.session.0), "text": "echo said-by-an-agent"});

    let fresh = call(&server, "send_message", to.clone()).await;
    assert!(
        fresh.is_err(),
        "it may be asking whether to trust its folder"
    );
    report(&at, "UserPromptSubmit", r#"{"prompt":"go"}"#).await;
    client.until_status(at.session, status::RUNNING).await;
    assert!(call(&server, "send_message", to.clone()).await.is_err());
    report(&at, "PermissionRequest", r#"{"tool_name":"Bash"}"#).await;
    client
        .until_status(at.session, status::NEEDS_FEEDBACK)
        .await;
    let asking = call(&server, "send_message", to.clone()).await;
    assert!(asking.unwrap_err().contains("only they can answer"));

    report(&at, "PostToolUse", r#"{"tool_name":"Bash"}"#).await;
    report(&at, "Stop", "{}").await;
    client
        .until_status(at.session, status::FINISHED_UNREAD)
        .await;
    client
        .send(Request::Attach {
            session: at.session,
            cols: 100,
            rows: 30,
        })
        .await;
    call(&server, "send_message", to).await.unwrap();
    assert!(
        client.appears("said-by-an-agent", PATIENCE).await,
        "{}",
        client.text()
    );
}

#[tokio::test]
async fn a_name_finds_every_copy_and_one_copy_has_to_be_named() {
    let here = start("mcp-here").await;
    let there = start("mcp-there").await;
    let both = async |links: &Links| {
        let near = Talk::here(&here.name, "desktop").await.unwrap();
        let mut far = Talk::here(&there.name, "box").await.unwrap();
        far.machine = "box".into();
        World::new(vec![near, far], Vec::new(), links)
    };
    // The same folder, so the same home online: one project with no help.
    let world = both(&Links::default()).await;
    let name = world.project(world.all()[0]).name.clone();
    let at = world.find(&name).unwrap();
    assert_eq!((at.talk, world.copies(at).len()), (0, 2));
    assert!(world.find_copy(&name).is_err());
    let far = world.name(world.copies(at)[1]);
    assert!(far.starts_with("box#"));
    assert_eq!(world.find_copy(&far).unwrap().talk, 1);

    let places: Vec<Place> = world.copies(at).iter().map(|c| world.place(*c)).collect();
    let mut links = Links::default();
    links.split(&places);
    let apart = both(&links).await;
    let which = apart.find(&name).unwrap_err();
    assert!(
        which.contains("desktop#") && which.contains("box#"),
        "{which}"
    );
    assert!(links.join(&places[..1], &places[1..]));
    assert_eq!(both(&links).await.copies(at).len(), 2);
}

#[tokio::test]
async fn a_box_manages_itself_and_nothing_else() {
    let at = start("mcp-box").await;
    let (mut server, _) = server(&at, true);
    server.on_a_box = true;
    let there = json!({"machine": "desktop"});
    let said = call(&server, "list_sessions", there).await.unwrap_err();
    assert!(said.contains("only manage this machine"), "{said}");
    let project = format!("here#{}", the_project(&at.daemon).0);
    let joining = json!({"project": project, "with": project});
    assert!(call(&server, "join_projects", joining).await.is_err());
    let own = call(&server, "list_sessions", json!({"machine": "here"}))
        .await
        .unwrap();
    assert_eq!(own["sessions"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn it_speaks_the_protocol() {
    let at = start("mcp-protocol").await;
    let (server, _) = server(&at, true);
    let ask = async |message: Value| hear(&server, &message.to_string()).await;
    let news = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(ask(news).await, None);
    let listed = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}))
        .await
        .unwrap();
    // Every one listed does something: none is met by "does nothing".
    for tool in listed["result"]["tools"].as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        let mut args = json!({});
        for needed in tool["inputSchema"]["required"].as_array().unwrap() {
            args[needed.as_str().unwrap()] = json!("nothing by this name");
        }
        if let Err(why) = call(&server, name, args).await {
            assert!(!why.contains("does nothing"), "{name}");
        }
    }
    let bad = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "x"}});
    assert_eq!(ask(bad).await.unwrap()["result"]["isError"], true);
    let odd = ask(json!({"jsonrpc": "2.0", "id": 3, "method": "resources/list"})).await;
    assert_eq!(odd.unwrap()["error"]["code"], -32601);
    assert!(hear(&server, "{").await.unwrap()["error"].is_object());
}

/// The program itself, as an agent's CLI starts it.
#[tokio::test]
async fn the_program_answers_on_stdin_and_stdout_and_goes_when_its_agent_does() {
    let test = "mcp-program";
    let at = start(test).await;
    let instance = format!("{test}-{}", std::process::id());
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_wf-daemon"))
        .arg("mcp")
        .env("WORKFLOW_INSTANCE", instance)
        .env("WORKFLOW_DATA_DIR", &at.state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut to = child.stdin.take().unwrap();
    let mut from = BufReader::new(child.stdout.take().unwrap()).lines();
    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
                       "params": {"protocolVersion": "2025-03-26"}});
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                      "params": {"name": "list_sessions", "arguments": {}}});
    let mut answers = Vec::new();
    for message in [hello, list] {
        to.write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
        let line = timeout(PATIENCE, from.next_line())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        answers.push(serde_json::from_str::<Value>(&line).unwrap());
    }
    assert_eq!(answers[0]["result"]["protocolVersion"], "2025-03-26");
    let text = answers[1]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains(&format!("here#{}", at.session.0)), "{text}");
    drop(to);
    assert!(timeout(PATIENCE, child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    assert!(at
        .daemon
        .subscribe()
        .0
        .iter()
        .any(|e| matches!(e, Entity::Session(_))));
}
