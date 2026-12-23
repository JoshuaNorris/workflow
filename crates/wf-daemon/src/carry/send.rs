//! `wf-daemon send <path> <machine>`: what the send-file skill runs, in any
//! session on any machine.
//!
//! On the desktop it is done there and then. On a box it is left for the
//! desktop to pick up ([`super::outbox`]), and this waits a while for it.
//!
//! | code | meaning |
//! |---|---|
//! | 0 | it is there |
//! | 1 | it did not go; the reason is on stderr |
//! | 2 | not asked properly |
//! | 5 | waiting for the desktop; it goes by itself when that is back |
//! | 6 | something different is there already; nothing was changed |
//! | 7 | the person was asked, and said no |

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{hub, outbox};

const USAGE: &str = "usage: wf-daemon send <file or folder> <machine> \
                     [--to <where>] [--from <machine>] [--replace]\n       \
                     wf-daemon send --check <id>";

/// One thing to send.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub from: String,
    pub path: String,
    pub to: String,
    pub dest: Option<String>,
    pub replace: bool,
}

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Landed {
        machine: String,
        path: String,
        files: usize,
        skipped: Vec<String>,
    },
    Exists {
        machine: String,
        paths: Vec<String>,
    },
    Failed(String),
    /// A secret, and where it is now.
    Kept {
        machine: String,
        place: String,
    },
    /// The person was asked, and said no.
    Refused,
    /// The person was asked about something an agent wants to do (M3.31), and
    /// said yes. Nothing was sent.
    Agreed,
}

impl Outcome {
    fn say(&self) -> u8 {
        match self {
            Outcome::Landed {
                machine,
                path,
                files,
                skipped,
            } => {
                println!("it is on {machine} at {path} ({files} file(s))");
                for link in skipped {
                    println!("not sent, because it is a link: {link}");
                }
                0
            }
            Outcome::Exists { machine, paths } => {
                eprintln!("nothing was sent: something different is already on {machine} at");
                for path in paths.iter().take(20) {
                    eprintln!("  {path}");
                }
                if let Some(more) = paths.len().checked_sub(20).filter(|n| *n > 0) {
                    eprintln!("  and {more} more");
                }
                6
            }
            Outcome::Failed(why) => {
                eprintln!("it was not sent: {why}");
                1
            }
            Outcome::Kept { machine, place } => {
                println!("it is on {machine} at {place}, and reads back the same");
                0
            }
            Outcome::Agreed => {
                println!("the answer on the desktop's screen was yes");
                0
            }
            Outcome::Refused => {
                eprintln!("nothing was sent: the answer on the desktop's screen was no");
                7
            }
        }
    }
}

enum Asked {
    Send(Job),
    Check(String),
}

pub fn run(args: &[String]) -> u8 {
    let Some(asked) = parse(args) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let outcome = match asked {
        Asked::Check(id) => outbox::wait(&id),
        Asked::Send(mut job) => {
            let here = job.from == "here";
            if here {
                job.path = full(&job.path).display().to_string();
            }
            if hub::hosts().is_empty() {
                // A box sends what it has; anything else is the desktop's.
                if !here {
                    eprintln!("only the desktop can fetch a file from another machine");
                    return 1;
                }
                if !Path::new(&job.path).exists() {
                    eprintln!("it was not sent: there is nothing at {}", job.path);
                    return 1;
                }
                outbox::post(&job).and_then(|id| outbox::wait(&id))
            } else {
                Ok(Ok(hub::file(&job, None)))
            }
        }
    };
    tell(outcome)
}

/// Say what came of it, and its exit code.
pub fn tell(outcome: io::Result<Result<Outcome, String>>) -> u8 {
    match outcome {
        Ok(Ok(outcome)) => outcome.say(),
        Ok(Err(waiting)) => {
            println!("{waiting}");
            5
        }
        Err(e) => {
            eprintln!("it was not sent: {e}");
            1
        }
    }
}

fn full(path: &str) -> PathBuf {
    let home = wf_agent::trust::home_dir().unwrap_or_default();
    match path.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => std::env::current_dir()
            .unwrap_or_default()
            .join(Path::new(path)),
    }
}

fn parse(args: &[String]) -> Option<Asked> {
    if let [flag, id] = args {
        if flag == "--check" {
            return Some(Asked::Check(id.clone()));
        }
    }
    let mut job = Job {
        from: "here".into(),
        path: String::new(),
        to: String::new(),
        dest: None,
        replace: false,
    };
    let mut plain = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--to" => job.dest = Some(args.next()?.clone()),
            "--from" => job.from.clone_from(args.next()?),
            "--replace" => job.replace = true,
            flag if flag.starts_with("--") => return None,
            _ => plain.push(arg.clone()),
        }
    }
    let [path, to] = plain.try_into().ok()?;
    (job.path, job.to) = (path, to);
    Some(Asked::Send(job))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_are_read_in_any_order() {
        let words = |text: &str| -> Vec<String> { text.split(' ').map(String::from).collect() };
        let Some(Asked::Send(job)) = parse(&words("a.txt --replace box --to ~/x")) else {
            panic!("not read");
        };
        assert_eq!((job.path.as_str(), job.to.as_str()), ("a.txt", "box"));
        assert_eq!((job.dest.as_deref(), job.replace), (Some("~/x"), true));
        for bad in ["a.txt", "a b c", "a b --to", "a b --force"] {
            assert!(parse(&words(bad)).is_none(), "{bad}");
        }
    }
}
