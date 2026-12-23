//! Moving a session, or sending a file, from one machine to another (M3.29).
//!
//! **The desktop carries everything.** It is the one machine that can reach
//! every other, so [`hub`] runs there and the two ends never speak to each
//! other. It asks each end with a command — `wf-daemon carry <verb>`, over the
//! same ssh as `record` (M3.28), or as a plain child when the end is this
//! machine — so an end needs the new build installed and nothing listening.
//!
//! A session moves in five steps, and **nothing is put away until the last**:
//!
//! | verb | where | what |
//! |---|---|---|
//! | `find` | from | which conversation, and which checkouts it worked in |
//! | `look` | to | is the project there, and which commits has it already |
//! | `out` | from | everything, as one stream ([`stream`]) |
//! | `in` | to | check all of it, then put it in place, or change nothing |
//! | `away` | from | put the conversation away, if it has not gone on since |
//!
//! * [`ends`] — what each verb is asked; [`source`] packs and [`dest`] puts in
//!   place.
//! * [`behind`] — what a session left here, so that it can come back.
//! * [`wants`] — which files a conversation made or changed, read off its
//!   transcript.
//! * [`git`] and [`repo`] — a checkout's unshared commits and unsaved work.
//! * [`paths`] — where a file goes on another machine, and which never go.
//! * [`file`] — one file or folder, with no session about it.
//! * [`outbox`] — a file sent from a box, which cannot reach the desktop and
//!   so waits for the desktop to ask.
//! * [`secret`] — a secret, by name: one [`entry`] of a file or a whole one,
//!   with the person's [`consent`] where it needs that.
//! * [`said`] — what a session has said lately, for an agent reading another.
//! * [`skill`] — the skills that let any session send either.
//!
//! Every verb reads one line of JSON on stdin, then a stream if it takes one,
//! and answers with one line of JSON, then a stream if it gives one.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

mod apply;
pub mod behind;
pub mod consent;
pub mod dest;
pub mod ends;
pub mod entry;
pub mod file;
pub mod git;
pub mod hub;
pub mod kept;
pub mod outbox;
pub mod paths;
pub mod repo;
pub mod said;
pub mod secret;
pub mod secret_words;
pub mod send;
pub mod skill;
pub mod source;
pub mod stream;
pub mod wants;

/// What a verb answers.
#[derive(Debug, Serialize, Deserialize)]
pub enum Reply<T> {
    Done(T),
    /// It did not happen, and nothing was changed unless the words say so.
    Failed(String),
    /// These are already there and different; nothing was changed.
    Exists(Vec<String>),
}

/// Where this machine writes down what sessions left on it ([`behind`]).
fn behind_dir() -> PathBuf {
    wf_core::dirs::instance_dir().join("moved")
}

/// A folder for files on their way through, made private, and gone when this
/// is dropped.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> io::Result<Scratch> {
        let dir = wf_core::dirs::instance_dir()
            .join("carry")
            .join(format!("{name}-{}", wf_agent::rand::uuid()));
        wf_core::dirs::private_dir(&dir)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `wf-daemon <word> …` for the words that belong here, or `None` for a word
/// that does not.
pub async fn command(args: &[String]) -> Option<ExitCode> {
    match args.first().map(String::as_str)? {
        "carry" => {
            let verb = args.get(1).cloned().unwrap_or_default();
            let done = tokio::task::spawn_blocking(move || verb_from_stdin(&verb)).await;
            Some(match done {
                Ok(Ok(())) => ExitCode::SUCCESS,
                Ok(Err(e)) => {
                    eprintln!("wf-daemon carry: {e}");
                    ExitCode::FAILURE
                }
                Err(_) => ExitCode::FAILURE,
            })
        }
        "outbox" => Some(match outbox::watch() {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }),
        "send" => {
            let args = args[1..].to_vec();
            let code = tokio::task::spawn_blocking(move || send::run(&args)).await;
            Some(ExitCode::from(code.unwrap_or(1)))
        }
        "secret" => {
            let args = args[1..].to_vec();
            let code = tokio::task::spawn_blocking(move || secret_words::run(&args)).await;
            Some(ExitCode::from(code.unwrap_or(1)))
        }
        "skill" => {
            let mut code = ExitCode::SUCCESS;
            match skill::install() {
                Ok(n) => {
                    println!("the send-file and send-secret skills are in {n} account folder(s)");
                }
                Err(e) => {
                    eprintln!("wf-daemon skill: {e}");
                    code = ExitCode::FAILURE;
                }
            }
            // With them, because this is the one thing every machine runs once
            // a new build is in place (M3.31).
            match crate::mcp::install::install() {
                Ok(n) => println!("agents in {n} account(s) can use Workflow itself"),
                Err(e) => {
                    eprintln!("wf-daemon skill: agents were not given Workflow: {e}");
                    code = ExitCode::FAILURE;
                }
            }
            Some(code)
        }
        _ => None,
    }
}

fn verb_from_stdin(verb: &str) -> io::Result<()> {
    let mut input = io::BufReader::new(io::stdin().lock());
    let mut out = io::BufWriter::new(io::stdout().lock());
    match verb {
        "find" => say(&mut out, ends::find(&ask(&mut input)?)),
        "look" => say(&mut out, ends::look(&ask(&mut input)?)),
        "out" => ends::out(&ask(&mut input)?, &mut out),
        "in" => {
            let asked = ask(&mut input)?;
            say(&mut out, ends::take_in(&asked, &mut input))
        }
        "away" => say(&mut out, ends::away(&ask(&mut input)?)),
        "file-out" => file::out(&ask(&mut input)?, &mut out),
        "file-in" => {
            let asked = ask(&mut input)?;
            write_line(&mut out, &file::take_in(&asked, &mut input))
        }
        "said" => say(&mut out, said::said(&ask(&mut input)?)),
        "secret-look" => say(&mut out, secret::look(&ask(&mut input)?)),
        "secret-out" => say(&mut out, secret::out(&ask(&mut input)?)),
        "secret-in" => write_line(&mut out, &secret::take_in(&ask(&mut input)?)),
        "answered" => say(&mut out, outbox::answered(&ask(&mut input)?)),
        other => Err(io::Error::other(format!("there is no {other:?}"))),
    }
}

fn ask<T: DeserializeOwned>(input: &mut impl BufRead) -> io::Result<T> {
    let mut line = String::new();
    input.read_line(&mut line)?;
    serde_json::from_str(line.trim().trim_start_matches('\u{feff}')).map_err(io::Error::other)
}

pub(crate) fn say<T: Serialize>(out: &mut impl Write, result: io::Result<T>) -> io::Result<()> {
    let reply = match result {
        Ok(value) => Reply::Done(value),
        Err(e) => Reply::Failed(e.to_string()),
    };
    write_line(out, &reply)
}

pub(crate) fn write_line<T: Serialize>(out: &mut impl Write, value: &T) -> io::Result<()> {
    serde_json::to_writer(&mut *out, value).map_err(io::Error::other)?;
    out.write_all(b"\n")?;
    out.flush()
}

pub(crate) fn fail<T>(what: impl Into<String>) -> io::Result<T> {
    Err(io::Error::other(what.into()))
}
