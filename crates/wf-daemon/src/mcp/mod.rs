//! `wf-daemon mcp`: what a person does in the list, as tools an agent can use
//! (M3.31).
//!
//! A program an agent's CLI starts for itself and speaks JSON-RPC to over
//! stdin and stdout. It is a client of the daemons, exactly as the app is, and
//! **the wire is unchanged for it**: nothing has to restart to be managed.
//!
//! * [`tools`] — what there is, as the agent is told it.
//! * [`projects`], [`sessions`] and [`moves`] — doing it.
//! * [`world`] — every machine's projects, and what a name in a call means.
//! * [`machines`] — a connection to each machine's daemon.
//! * [`approval`] — the person's yes, where one is needed.
//! * [`install`] — telling each account's CLI that this is here.
//!
//! **What an agent may not do.** Ending running work, or deleting a checkout,
//! needs a yes on the desktop's screen. A session asking its person something
//! cannot be answered from here at all ([`sessions`]). And an agent on a box
//! reaches that box only, because a box has no hosts file and no way out.
//!
//! None of this holds an agent that is set on getting round it: one that can
//! run programs can end them. It is there so that none does so in passing.

use std::collections::BTreeSet;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinSet;

use wf_core::links;

pub mod approval;
pub mod install;
pub mod machines;
pub mod moves;
pub mod projects;
pub mod sessions;
pub mod tools;
pub mod world;

use crate::boxes::Host;
use crate::carry::{hub, outbox};
use approval::Approve;
use machines::Talk;
use world::World;

/// Asks the person, and says whether they agreed. Blocking.
pub type Approver = Arc<dyn Fn(&Approve) -> io::Result<bool> + Send + Sync>;

/// What this machine is, and how it is reached.
pub struct Server {
    /// The daemon's address here.
    pub address: String,
    /// The boxes. None on a box.
    pub hosts: Vec<Host>,
    pub links: PathBuf,
    /// Whether this machine is one the desktop manages.
    pub on_a_box: bool,
    pub approver: Approver,
    /// Sessions picked up again from here, which may be spoken to before they
    /// have said anything ([`sessions::free`]).
    pub restarted: Mutex<BTreeSet<String>>,
}

impl Server {
    pub fn new(address: String) -> Server {
        let hosts = hub::hosts();
        let on_a_box = hosts.is_empty() && outbox::is_a_box();
        let approver: Approver = if on_a_box {
            Arc::new(Approve::put_to_the_desktop)
        } else {
            Arc::new(|ask: &Approve| ask.put_to_them("the desktop"))
        };
        Server {
            address,
            hosts,
            links: links::file(),
            on_a_box,
            approver,
            restarted: Mutex::new(BTreeSet::new()),
        }
    }

    /// What this machine is called in a reference.
    pub fn label(&self) -> &'static str {
        if self.hosts.is_empty() {
            "here"
        } else {
            "desktop"
        }
    }

    pub async fn here(&self) -> Result<Talk, String> {
        Talk::here(&self.address, self.label()).await
    }

    /// One machine, by what the agent calls it.
    pub async fn machine(&self, name: &str) -> Result<Talk, String> {
        let name = name.trim();
        let is = |other: &str| other.eq_ignore_ascii_case(name);
        if let Some(host) = self.hosts.iter().find(|h| is(&h.name) || is(&h.ssh)) {
            return Talk::there(host).await;
        }
        if name.is_empty() || is("here") || is("this machine") || is(self.label()) {
            return self.here().await;
        }
        if self.on_a_box {
            return Err(format!(
                "an agent on this machine can only manage this machine (call it `here`); \
                 for {name}, ask an agent on the desktop"
            ));
        }
        let names: Vec<&str> = self.hosts.iter().map(|h| h.name.as_str()).collect();
        Err(format!(
            "there is no machine called {name}; there is {} {}",
            self.label(),
            names.join(" ")
        ))
    }

    /// The machine a reference (`studio-box-1#17`) is on, and the number.
    pub async fn follow(
        &self,
        reference: &str,
    ) -> Result<(Talk, wf_core::proto::EntityId), String> {
        let split = reference.trim().rsplit_once('#');
        let Some((machine, Ok(id))) = split.map(|(m, id)| (m, id.parse())) else {
            return Err(format!(
                "{reference:?} is not a reference; they look like {}#17, and the list tools give \
                 them",
                self.label()
            ));
        };
        Ok((self.machine(machine).await?, wf_core::proto::EntityId(id)))
    }

    /// Every machine that answers.
    pub async fn world(&self) -> Result<World, String> {
        let mut asking = JoinSet::new();
        for (i, host) in self.hosts.iter().cloned().enumerate() {
            asking.spawn(async move { (i, Talk::there(&host).await) });
        }
        let mut talks = Vec::new();
        let mut missed = Vec::new();
        match self.here().await {
            Ok(talk) => talks.push(talk),
            Err(why) if self.hosts.is_empty() => return Err(why),
            Err(why) => missed.push(why),
        }
        let mut answers: Vec<_> = asking.join_all().await;
        answers.sort_by_key(|(i, _)| *i);
        for (i, answer) in answers {
            match answer {
                Ok(talk) => talks.push(talk),
                Err(why) => missed.push(format!("{} not reached: {why}", self.hosts[i].name)),
            }
        }
        Ok(World::new(talks, missed, &links::load(&self.links)))
    }

    /// Ask the person, and carry on only if they agree.
    pub async fn agreed(&self, what: String, costs: &str) -> Result<(), String> {
        let ask = Approve {
            what,
            costs: costs.to_string(),
        };
        let approver = Arc::clone(&self.approver);
        let answer = tokio::task::spawn_blocking(move || approver(&ask)).await;
        match answer {
            Ok(Ok(true)) => Ok(()),
            Ok(Ok(false)) => Err(
                "the person was asked on the desktop's screen and said no; nothing was changed. \
                 Do not ask again or do it another way"
                    .into(),
            ),
            Ok(Err(why)) => Err(format!("nothing was changed: {why}")),
            Err(_) => Err("nothing was changed: the person could not be asked".into()),
        }
    }
}

/// Serve on this process's stdin and stdout until the agent goes.
pub async fn serve(address: String) {
    let server = Arc::new(Server::new(address));
    let (out, mut answers) = mpsc::unbounded_channel::<Value>();
    let writing = tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(answer) = answers.recv().await {
            let line = format!("{answer}\n");
            if stdout.write_all(line.as_bytes()).await.is_err() || stdout.flush().await.is_err() {
                return;
            }
        }
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut calls = JoinSet::new();
    while let Ok(Some(line)) = lines.next_line().await {
        // Each on its own: one waiting for a yes must not hold up the rest.
        let (server, out) = (Arc::clone(&server), out.clone());
        calls.spawn(async move {
            if let Some(answer) = hear(&server, &line).await {
                let _ = out.send(answer);
            }
        });
        while calls.try_join_next().is_some() {}
    }
    // The agent has gone. What it asked for and was not told about is left
    // undone, a question on the screen included.
    calls.shutdown().await;
    drop(out);
    let _ = writing.await;
}

/// The protocol versions this speaks: it uses nothing they differ in.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

/// One message in, and its answer if it wants one.
pub async fn hear(server: &Server, line: &str) -> Option<Value> {
    if line.trim().is_empty() {
        return None;
    }
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        let error = json!({"code": -32700, "message": "that is not JSON"});
        return Some(json!({"jsonrpc": "2.0", "id": null, "error": error}));
    };
    // Without an id it is news, and none of it matters here.
    let id = message.get("id")?.clone();
    let params = &message["params"];
    let result = match message["method"].as_str()? {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = VERSIONS
                .iter()
                .find(|v| **v == asked)
                .unwrap_or(&VERSIONS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "workflow", "version": env!("CARGO_PKG_VERSION")},
                "instructions": tools::instructions(server),
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools::list()}),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            told(tools::call(server, name, &params["arguments"]).await)
        }
        other => {
            let error = json!({"code": -32601, "message": format!("there is no {other}")});
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// What a tool made, as the agent reads it.
fn told(outcome: Result<Value, String>) -> Value {
    let (text, failed) = match outcome {
        Ok(Value::String(text)) => (text, false),
        Ok(value) => (
            serde_json::to_string_pretty(&value).unwrap_or_default(),
            false,
        ),
        Err(why) => (why, true),
    };
    json!({"content": [{"type": "text", "text": text}], "isError": failed})
}
