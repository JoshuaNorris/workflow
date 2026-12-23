//! Files and secrets a box wants sent, waiting for the desktop.
//!
//! A box cannot reach the desktop, and some should not be able to. So `send` on
//! a box leaves a note in a folder, and the desktop's daemon keeps one quiet
//! connection to each box — `wf-daemon outbox`, over ssh — that tells it when
//! there is one. The desktop does the sending and leaves the answer beside the
//! note. With the desktop off the note waits.
//!
//! A note is taken by renaming it, and one that was taken and never answered
//! is offered again on the next connection: the desktop may have stopped half
//! way. Sending a file twice is harmless, because one already there and the
//! same is left alone. But the person may have been asked about it, and must
//! not be asked twice, so the desktop remembers those it has in hand
//! ([`IN_HAND`]).

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};

use super::hub::{self, Machine};
use super::secret::{self, Ask};
use super::send::{Job, Outcome};
use super::{fail, write_line, Reply};
use crate::boxes::{self, Host};
use crate::mcp::approval::Approve;

/// How often a box looks at its own folder.
const LOOK: Duration = Duration::from_secs(1);
/// How often it says it is there, so a connection that died is found out.
const BEAT: Duration = Duration::from_secs(5);
/// How long after the last sign of the desktop it counts as away.
const AWAY: Duration = Duration::from_secs(20);
/// How long `send` waits before saying it is still on its way: less than the
/// two minutes a session gives a command.
const PATIENCE: Duration = Duration::from_secs(100);
/// How long an answer nobody came back for is kept.
const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How often the desktop tries a box it has no connection to.
const AGAIN: Duration = Duration::from_secs(30);

/// What a note can ask for.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Wanted {
    File(Job),
    Secret(Ask),
    Approve(Approve),
}

impl Wanted {
    fn carry(&self, host: &Host) -> Outcome {
        match self {
            Wanted::File(job) => hub::file(job, Some(host)),
            Wanted::Secret(ask) => secret::carry(ask, Some(host), None),
            Wanted::Approve(ask) => match ask.put_to_them(&host.name) {
                Ok(true) => Outcome::Agreed,
                Ok(false) => Outcome::Refused,
                Err(e) => Outcome::Failed(e.to_string()),
            },
        }
    }

    fn said(&self) -> String {
        match self {
            Wanted::File(job) => format!("send {} to {}", job.path, job.to),
            Wanted::Secret(ask) => ask.said(),
            Wanted::Approve(ask) => format!("may an agent: {}", ask.what),
        }
    }
}

/// A note, as the desktop hears it.
#[derive(Debug, Serialize, Deserialize)]
struct Posted {
    id: String,
    job: Wanted,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Answered {
    pub id: String,
    pub outcome: Outcome,
}

fn dir() -> io::Result<PathBuf> {
    let dir = wf_core::dirs::instance_dir().join("outbox");
    wf_core::dirs::private_dir(&dir)?;
    Ok(dir)
}

/// An id becomes part of a file's name.
fn checked(id: &str) -> io::Result<&str> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return fail("that is not the id of something sent");
    }
    Ok(id)
}

/// Written whole or not at all, because the other side is watching for it.
fn write(dir: &Path, name: &str, value: &impl Serialize) -> io::Result<()> {
    let beside = dir.join(format!("{name}.part"));
    std::fs::write(
        &beside,
        serde_json::to_vec(value).map_err(io::Error::other)?,
    )?;
    std::fs::rename(&beside, dir.join(name))
}

/// Leave a note. Its id, to ask after it by.
pub fn post(job: &impl Serialize) -> io::Result<String> {
    let id = wf_agent::rand::uuid();
    write(&dir()?, &format!("{id}.post"), job)?;
    Ok(id)
}

/// Wait for an answer: what came of it, or words for why there is none yet.
pub fn wait(id: &str) -> io::Result<Result<Outcome, String>> {
    let (dir, id) = (dir()?, checked(id)?);
    let name = |kind: &str| dir.join(format!("{id}.{kind}"));
    let began = SystemTime::now();
    loop {
        if let Ok(text) = std::fs::read(name("done")) {
            let outcome = serde_json::from_slice(&text).map_err(io::Error::other)?;
            let _ = std::fs::remove_file(name("done"));
            return Ok(Ok(outcome));
        }
        let (posted, taken) = (name("post").exists(), name("taken").exists());
        if !posted && !taken && !name("done").exists() {
            return fail("nothing by that id is waiting to be sent");
        }
        let waited = began.elapsed().unwrap_or_default();
        let after = format!("to see what came of it: wf-daemon send --check {id}");
        if posted && waited > LOOK * 3 && age(&dir.join("desktop")).is_none_or(|a| a > AWAY) {
            return Ok(Err(format!(
                "the desktop is not connected; it will be sent when it is back\n{after}"
            )));
        }
        if waited > PATIENCE {
            return Ok(Err(format!(
                "it is still on its way, or waiting for a yes on the desktop's screen\n{after}"
            )));
        }
        std::thread::sleep(LOOK / 4);
    }
}

/// Whether the desktop has ever kept a connection to this machine, which is
/// what makes this one a box.
pub fn is_a_box() -> bool {
    wf_core::dirs::instance_dir()
        .join("outbox")
        .join("desktop")
        .exists()
}

/// Leave a question and wait for its answer, for `patience`. Unlike something
/// to send, one nobody answered is taken back: a yes that came after whoever
/// asked had given up would be a yes to nothing.
pub fn settle(question: &impl Serialize, patience: Duration) -> io::Result<Outcome> {
    let dir = dir()?;
    if age(&dir.join("desktop")).is_none_or(|a| a > AWAY) {
        return fail("this needs a yes on the desktop's screen, and the desktop is not connected");
    }
    let id = post(question)?;
    let done = dir.join(format!("{id}.done"));
    let began = SystemTime::now();
    while began.elapsed().unwrap_or_default() < patience {
        if let Ok(text) = std::fs::read(&done) {
            let _ = std::fs::remove_file(&done);
            return serde_json::from_slice(&text).map_err(io::Error::other);
        }
        std::thread::sleep(LOOK / 4);
    }
    let _ = std::fs::remove_file(dir.join(format!("{id}.post")));
    fail("nobody answered the question on the desktop's screen")
}

fn age(path: &Path) -> Option<Duration> {
    let written = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(written.elapsed().unwrap_or_default())
}

fn all(dir: &Path, kind: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == kind))
        .collect();
    found.sort();
    found
}

/// `wf-daemon outbox`, on a box: print each note as it is left, for as long as
/// anyone is reading.
pub fn watch() -> io::Result<()> {
    let dir = dir()?;
    for path in all(&dir, "taken") {
        std::fs::rename(&path, path.with_extension("post"))?;
    }
    for path in all(&dir, "done") {
        if age(&path).is_some_and(|age| age > KEPT) {
            let _ = std::fs::remove_file(path);
        }
    }
    let mut out = io::stdout().lock();
    let mut since = BEAT;
    loop {
        if since >= BEAT {
            since = Duration::ZERO;
            out.write_all(b"\n")?;
            out.flush()?;
            std::fs::write(dir.join("desktop"), b"")?;
        }
        for path in all(&dir, "post") {
            let job = std::fs::read(&path)
                .ok()
                .and_then(|text| serde_json::from_slice::<Wanted>(&text).ok());
            let id = path.file_stem().unwrap_or_default().to_string_lossy();
            let Some(job) = job else {
                // Not something this build left, and never will be readable.
                let _ = std::fs::rename(&path, path.with_extension("unread"));
                continue;
            };
            let id = id.into_owned();
            std::fs::rename(&path, path.with_extension("taken"))?;
            write_line(&mut out, &Posted { id, job })?;
        }
        std::thread::sleep(LOOK);
        since += LOOK;
    }
}

/// `wf-daemon carry answered`, on a box: the desktop saying what came of one.
pub fn answered(asked: &Answered) -> io::Result<()> {
    let (dir, id) = (dir()?, checked(&asked.id)?);
    write(&dir, &format!("{id}.done"), &asked.outcome)?;
    let _ = std::fs::remove_file(dir.join(format!("{id}.taken")));
    Ok(())
}

/// On the desktop: keep a connection to every box in the hosts file, for as
/// long as the daemon runs.
pub async fn tend() {
    let mut open: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
    let mut tick = tokio::time::interval(AGAIN);
    loop {
        tick.tick().await;
        let hosts = hub::hosts();
        open.retain(|name, task| {
            let wanted = hosts.iter().any(|h| h.name == *name);
            if !wanted {
                task.abort();
            }
            wanted && !task.is_finished()
        });
        for host in hosts {
            open.entry(host.name.clone())
                .or_insert_with(|| tokio::spawn(listen(host)));
        }
    }
}

/// The notes this machine has taken up, by box and id, and what came of each
/// that is finished but which its box has not been told of. A connection that
/// drops while the person is being asked offers its note again.
static IN_HAND: Mutex<BTreeMap<(String, String), Option<Outcome>>> = Mutex::new(BTreeMap::new());

/// See to one note, to the box being told. Whether it was.
fn see_to(host: &Host, id: String, job: &Wanted) -> bool {
    let key = (host.name.clone(), id.clone());
    let in_hand = || IN_HAND.lock().expect("in-hand lock");
    let done = match in_hand().entry(key.clone()) {
        Entry::Occupied(known) => match known.get() {
            // Being seen to already, and told by whoever is.
            None => return true,
            Some(outcome) => Some(outcome.clone()),
        },
        Entry::Vacant(new) => {
            new.insert(None);
            None
        }
    };
    let outcome = done.unwrap_or_else(|| {
        let outcome = job.carry(host);
        crate::log(format_args!("{}: {}: {outcome:?}", host.name, job.said()));
        in_hand().insert(key.clone(), Some(outcome.clone()));
        outcome
    });
    let answer = Answered { id, outcome };
    let told = Machine::Box(host.clone()).ask::<()>("answered", &answer, None, None);
    let told = matches!(told, Ok(Reply::Done(())));
    if told {
        in_hand().remove(&key);
    }
    told
}

/// One connection, to its end. A box that is down, or not rebuilt yet, ends it
/// at once and is tried again.
async fn listen(host: Host) {
    let Some((program, args)) = boxes::told(&host, "outbox") else {
        return;
    };
    let mut command = tokio::process::Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    hub::no_window(command.as_std_mut());
    let Ok(mut child) = command.spawn() else {
        return;
    };
    let Some(stdout) = child.stdout.take() else {
        return;
    };
    let mut lines = BufReader::new(stdout).lines();
    // Each note is seen to on its own: one waiting for the person's yes must
    // not hold up the next.
    let (untold, mut failed) = tokio::sync::mpsc::unbounded_channel();
    loop {
        let line = tokio::select! {
            line = lines.next_line() => line,
            // Not told: the note is still there as taken, and is offered again
            // on the next connection.
            _ = failed.recv() => return,
        };
        let Ok(Some(line)) = line else { return };
        let Ok(Posted { id, job }) = serde_json::from_str(&line) else {
            continue;
        };
        let (host, untold) = (host.clone(), untold.clone());
        tokio::task::spawn_blocking(move || {
            if !see_to(&host, id, &job) {
                let _ = untold.send(());
            }
        });
    }
}
