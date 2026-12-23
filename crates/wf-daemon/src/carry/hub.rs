//! The machine in the middle: asking each end, and carrying what one gives to
//! the other.
//!
//! What passes through is written to a private folder here and deleted after.
//! Straight through from one end to the other would be quicker, and then a
//! connection that dropped at the first end would be found out by the second.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde::de::DeserializeOwned;
use serde::Serialize;

use wf_core::proto::{Carried, Carry};

use super::ends::{Away, Find, Found, Look, Out, TakenIn, Where};
use super::file::{About, FileIn, FileOut, Landed};
use super::send::{Job, Outcome};
use super::{consent, fail, secret, write_line, Reply, Scratch};
use crate::boxes::{self, Host};

/// One end.
#[derive(Clone)]
pub enum Machine {
    Here,
    Box(Host),
}

impl Machine {
    /// How a person is told which machine.
    pub fn called(&self) -> &str {
        match self {
            Machine::Here => "the desktop",
            Machine::Box(host) => &host.name,
        }
    }

    /// The machine a link names: empty is this one.
    fn named(name: &str) -> io::Result<Machine> {
        if name.is_empty() {
            return Ok(Machine::Here);
        }
        hosts()
            .into_iter()
            .find(|h| h.name == name)
            .map(Machine::Box)
            .ok_or_else(|| io::Error::other(format!("there is no machine called {name}")))
    }

    /// The machine a person means.
    pub fn meant(name: &str) -> io::Result<Machine> {
        let name = name.trim();
        let is = |other: &str| other.eq_ignore_ascii_case(name);
        let hosts = hosts();
        if let Some(host) = hosts.iter().find(|h| is(&h.name) || is(&h.ssh)) {
            return Ok(Machine::Box(host.clone()));
        }
        let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
        if ["desktop", "the desktop", "laptop", "here"]
            .iter()
            .any(|n| is(n))
            || (!computer.is_empty() && is(&computer))
        {
            return Ok(Machine::Here);
        }
        let names: Vec<&str> = hosts.iter().map(|h| h.name.as_str()).collect();
        fail(format!(
            "there is no machine called {name}; there is desktop, {}",
            names.join(", ")
        ))
    }

    fn command(&self, words: &str) -> io::Result<Command> {
        let mut command = match self {
            Machine::Here => {
                let mut command = Command::new(std::env::current_exe()?);
                command.args(words.split(' '));
                command
            }
            Machine::Box(host) => {
                let (program, args) = boxes::told(host, words).ok_or_else(|| {
                    io::Error::other(format!("there is no way to ask {}", host.name))
                })?;
                let mut command = Command::new(program);
                command.args(args);
                command
            }
        };
        no_window(&mut command);
        Ok(command)
    }

    /// Ask this end to do one thing. `give` is a file to send after the
    /// question, `keep` where to write what follows the answer.
    pub fn ask<T: DeserializeOwned>(
        &self,
        verb: &str,
        question: &impl Serialize,
        give: Option<&Path>,
        keep: Option<&Path>,
    ) -> io::Result<Reply<T>> {
        let named = |e: io::Error| io::Error::other(format!("{}: {e}", self.called()));
        self.ask_plainly(verb, question, give, keep).map_err(named)
    }

    fn ask_plainly<T: DeserializeOwned>(
        &self,
        verb: &str,
        question: &impl Serialize,
        give: Option<&Path>,
        keep: Option<&Path>,
    ) -> io::Result<Reply<T>> {
        let mut first = Vec::new();
        write_line(&mut first, question)?;
        let give = give.map(File::open).transpose()?;
        let mut child = self
            .command(&format!("carry {verb}"))?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped");
        let giving = std::thread::spawn(move || -> io::Result<()> {
            stdin.write_all(&first)?;
            if let Some(mut file) = give {
                io::copy(&mut file, &mut stdin)?;
            }
            stdin.flush()
        });
        let mut stderr = child.stderr.take().expect("piped");
        let complaining = std::thread::spawn(move || {
            let mut said = Vec::new();
            let _ = stderr.read_to_end(&mut said);
            String::from_utf8_lossy(&said).into_owned()
        });
        let mut stdout = BufReader::new(child.stdout.take().expect("piped"));
        let mut line = String::new();
        let heard = stdout.read_line(&mut line).and_then(|_| match keep {
            Some(path) => io::copy(&mut stdout, &mut File::create(path)?).map(drop),
            None => Ok(()),
        });
        // Closed before the wait, so an end still printing is not waited on.
        drop(stdout);
        let status = child.wait()?;
        let _ = giving.join();
        let said = complaining.join().unwrap_or_default();
        let reply = serde_json::from_str(line.trim());
        match (reply, status.success()) {
            (Ok(reply), true) => heard.map(|()| reply),
            (_, ok) => {
                // ssh may warn of something else first; what stopped it is last.
                let why = said.lines().rev().find(|l| !l.trim().is_empty());
                fail(match why {
                    Some(why) if !ok => why.trim().to_string(),
                    _ => "it did not understand; run `cargo rebuild` to bring it up to date".into(),
                })
            }
        }
    }

    pub fn done<T: DeserializeOwned>(
        &self,
        verb: &str,
        question: &impl Serialize,
        give: Option<&Path>,
        keep: Option<&Path>,
    ) -> io::Result<T> {
        match self.ask(verb, question, give, keep)? {
            Reply::Done(value) => Ok(value),
            Reply::Failed(why) => fail(format!("{}: {why}", self.called())),
            Reply::Exists(_) => fail(format!("{}: something is there already", self.called())),
        }
    }
}

pub fn hosts() -> Vec<Host> {
    boxes::hosts(&wf_core::dirs::data_dir().join("hosts.json"))
}

/// The sessions on the move, so one asked for twice goes once.
static MOVING: Mutex<BTreeSet<(String, u64)>> = Mutex::new(BTreeSet::new());

struct Moving((String, u64));

impl Drop for Moving {
    fn drop(&mut self) {
        MOVING.lock().expect("moving lock").remove(&self.0);
    }
}

/// Move a session. Blocking, and it can take minutes.
pub fn session(what: &Carry) -> io::Result<Carried> {
    if what.from.machine == what.to.machine {
        return fail("it is on that machine already");
    }
    let key = (what.from.machine.clone(), what.session.0);
    if !MOVING.lock().expect("moving lock").insert(key.clone()) {
        return fail("that session is being moved already");
    }
    let _moving = Moving(key);
    let (from, to) = (
        Machine::named(&what.from.machine)?,
        Machine::named(&what.to.machine)?,
    );
    let session = what.session;
    let project = Where {
        path: what.to.path.clone(),
        agent: what.to.agent.clone(),
    };
    let found: Found = from.done("find", &Find { session }, None, None)?;
    let look = Look {
        project: project.clone(),
        checkouts: found.checkouts,
    };
    let have = to.done("look", &look, None, None)?;
    let scratch = Scratch::new("hub")?;
    let package = scratch.0.join("session");
    let out = Out {
        session,
        checkouts: look.checkouts,
        have,
    };
    from.done::<()>("out", &out, None, Some(&package))?;
    let taken: TakenIn = to.done("in", &project, Some(&package), None)?;
    let mut left = taken.left;
    let away = Away {
        session,
        conversation: found.conversation,
        length: taken.length,
    };
    // It has moved by now, whatever comes of this, and the person must hear
    // that there are two of it rather than that it failed.
    if let Err(e) = from.done::<()>("away", &away, None, None) {
        left.insert(
            0,
            format!("the session is still in the list where it was as well ({e})"),
        );
    }
    Ok(Carried {
        machine: what.to.machine.clone(),
        left,
    })
}

/// Send a file or folder. `asked_by` is the box that wants it sent, when it was
/// not this machine: what it may send is its own, and where it may put it is
/// limited ([`super::paths::is_open_to_boxes`]).
pub fn file(job: &Job, asked_by: Option<&Host>) -> Outcome {
    file_or(job, asked_by).unwrap_or_else(|e| Outcome::Failed(e.to_string()))
}

fn file_or(job: &Job, asked_by: Option<&Host>) -> io::Result<Outcome> {
    let from = match asked_by {
        Some(host) => Machine::Box(host.clone()),
        None => Machine::meant(&job.from)?,
    };
    let to = Machine::meant(&job.to)?;
    let scratch = Scratch::new("hub")?;
    let package = scratch.0.join("files");
    let path = job.path.clone();
    let about: About = from.done("file-out", &FileOut { path }, None, Some(&package))?;
    let skipped = about.skipped.clone();
    let fetched = asked_by.is_none() && matches!(from, Machine::Box(_));
    if let Some(private) = &about.private {
        if secret::must_ask(&from, &to, fetched) {
            let question = format!(
                "A session on {} asks to send a private file.\n\nFile: {}\nFrom: {}\nTo: {}\n\n\
                 OK sends it. Cancel refuses.",
                asked_by.map_or(Machine::Here.called(), |host| &host.name),
                consent::shown(private)?,
                from.called(),
                to.called(),
            );
            let patience = asked_by.is_none().then_some(secret::PATIENCE);
            if !consent::ask(consent::SECRET, question, patience)? {
                return Ok(Outcome::Refused);
            }
        }
    }
    let question = FileIn {
        about,
        to: job.dest.clone(),
        replace: job.replace,
        from_a_box: asked_by.is_some(),
    };
    let reply: Reply<Landed> = to.ask("file-in", &question, Some(&package), None)?;
    Ok(match reply {
        Reply::Done(landed) => Outcome::Landed {
            machine: to.called().to_string(),
            path: landed.path,
            files: landed.files,
            skipped,
        },
        Reply::Failed(why) => Outcome::Failed(format!("{}: {why}", to.called())),
        Reply::Exists(paths) => Outcome::Exists {
            machine: to.called().to_string(),
            paths,
        },
    })
}

/// No console window for each program run: the daemon has none of its own, and
/// Windows would open one.
pub fn no_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = command;
}
