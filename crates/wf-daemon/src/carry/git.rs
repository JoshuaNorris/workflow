//! Running git at either end of a move.
//!
//! Separate from `wf_agent::worktree`'s runner because a move needs what that
//! one has no use for: names fed on stdin, a second index, raw bytes back. And
//! because it must disturb nothing: no hooks, no prompts, no housekeeping, and
//! names taken as names rather than patterns.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone)]
pub struct Git {
    dir: PathBuf,
    index: Option<PathBuf>,
}

impl Git {
    pub fn at(dir: &Path) -> Git {
        Git {
            dir: dir.to_path_buf(),
            index: None,
        }
    }

    /// The same, with a staging area of its own, so a person's is left alone.
    pub fn with_index(&self, index: &Path) -> Git {
        Git {
            dir: self.dir.clone(),
            index: Some(index.to_path_buf()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        command
            .args([
                "-c",
                "core.hooksPath=.no-hooks-while-moving",
                "-c",
                "gc.auto=0",
                "-c",
                "maintenance.auto=false",
                "-c",
                "advice.detachedHead=false",
            ])
            .args(args)
            .current_dir(&self.dir)
            .env("GIT_LITERAL_PATHSPECS", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
        if let Some(index) = &self.index {
            command.env("GIT_INDEX_FILE", index);
        }
        // A commit made to carry unsaved work is nobody's, and must not fail
        // for a machine where git was never told a name.
        for who in ["AUTHOR", "COMMITTER"] {
            command.env(format!("GIT_{who}_NAME"), "Workflow");
            command.env(format!("GIT_{who}_EMAIL"), "workflow@localhost");
        }
        super::hub::no_window(&mut command);
        command
    }

    /// Run it with `input` on stdin, and hand back what it printed.
    pub fn feed(&self, args: &[&str], input: &[u8]) -> io::Result<Vec<u8>> {
        let mut child = self
            .command(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped");
        let input = input.to_vec();
        // On a thread of its own: git prints while it reads, and the two pipes
        // would otherwise fill and wait for each other.
        let feeding = std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
        let out = child.wait_with_output()?;
        let _ = feeding.join();
        if out.status.success() {
            return Ok(out.stdout);
        }
        let why = String::from_utf8_lossy(&out.stderr);
        Err(io::Error::other(format!(
            "git {} failed in {}: {}",
            args.first().unwrap_or(&""),
            self.dir.display(),
            why.trim()
        )))
    }

    pub fn run(&self, args: &[&str]) -> io::Result<String> {
        let out = self.feed(args, b"")?;
        Ok(String::from_utf8_lossy(&out).trim_end().to_string())
    }

    /// The same, for a question whose "no" is a failure.
    pub fn maybe(&self, args: &[&str]) -> Option<String> {
        self.run(args).ok().filter(|said| !said.is_empty())
    }

    pub fn yes(&self, args: &[&str]) -> bool {
        self.run(args).is_ok()
    }

    /// Whether git ignores this file. The one command here that will not be
    /// told to take a name as a name.
    pub fn ignores(&self, path: &Path) -> bool {
        self.command(&["check-ignore", "--quiet"])
            .arg(path)
            .env_remove("GIT_LITERAL_PATHSPECS")
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|out| out.status.success())
    }

    /// Names printed with a NUL after each.
    pub fn names(&self, args: &[&str]) -> io::Result<Vec<String>> {
        Ok(split(&self.feed(args, b"")?))
    }

    /// The checkout this folder is in, at its top.
    pub fn top(&self) -> Option<PathBuf> {
        let said = self.maybe(&["rev-parse", "--show-toplevel"])?;
        crate::projects::tidy(Path::new(&said)).ok()
    }

    pub fn commit(&self, name: &str) -> Option<String> {
        let name = format!("{name}^{{commit}}");
        self.maybe(&["rev-parse", "--verify", "--quiet", &name])
    }

    pub fn branch(&self) -> Option<String> {
        self.maybe(&["symbolic-ref", "--short", "--quiet", "HEAD"])
    }

    /// Whether everything in `older` is in `newer`.
    pub fn contains(&self, newer: &str, older: &str) -> bool {
        self.yes(&["merge-base", "--is-ancestor", older, newer])
    }

    /// Every file of a commit, with what it holds.
    pub fn tree(&self, commit: &str) -> io::Result<HashMap<String, String>> {
        let listed = self.names(&["ls-tree", "-r", "-z", "--full-tree", commit])?;
        Ok(listed
            .into_iter()
            .filter_map(|line| {
                let (about, name) = line.split_once('\t')?;
                let holds = about.split(' ').nth(2)?;
                Some((name.to_string(), holds.to_string()))
            })
            .collect())
    }

    /// What is unsaved here: changed, deleted and new files, not the ignored
    /// ones, from the top of the checkout. A checkout inside this one is its
    /// own and is left out.
    pub fn unsaved(&self) -> io::Result<Vec<Unsaved>> {
        let listed = self.names(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=all",
            "--no-renames",
        ])?;
        Ok(listed
            .into_iter()
            .filter_map(|line| {
                let (code, path) = (line.get(..2)?, line.get(3..)?);
                (!path.ends_with('/')).then(|| Unsaved {
                    added: code.starts_with('A'),
                    path: path.to_string(),
                })
            })
            .collect())
    }

    /// What these files hold now, as git would store them. One that is not
    /// there is not in the answer.
    pub fn holds(&self, paths: &[String]) -> io::Result<HashMap<String, String>> {
        self.hashed(paths, &["hash-object", "--stdin-paths"])
    }

    /// The same byte for byte, with no line endings levelled. Needs no
    /// checkout.
    pub fn bytes(&self, paths: &[String]) -> io::Result<HashMap<String, String>> {
        self.hashed(paths, &["hash-object", "--no-filters", "--stdin-paths"])
    }

    fn hashed(&self, paths: &[String], args: &[&str]) -> io::Result<HashMap<String, String>> {
        let there: Vec<&String> = paths
            .iter()
            .filter(|p| !p.contains('\n') && self.dir.join(p).is_file())
            .collect();
        let mut input = String::new();
        for path in &there {
            input.push_str(path);
            input.push('\n');
        }
        let out = self.feed(args, input.as_bytes())?;
        let out = String::from_utf8_lossy(&out).into_owned();
        Ok(there
            .into_iter()
            .cloned()
            .zip(out.lines().map(str::to_string))
            .collect())
    }

    /// What this checkout is in the middle of, if anything: a state that is
    /// more than its files and commits, and so cannot be carried.
    pub fn unfinished(&self) -> Option<&'static str> {
        const STATES: [(&str, &str); 5] = [
            ("MERGE_HEAD", "a merge"),
            ("rebase-merge", "a rebase"),
            ("rebase-apply", "a rebase"),
            ("CHERRY_PICK_HEAD", "a cherry-pick"),
            ("REVERT_HEAD", "a revert"),
        ];
        STATES.iter().find_map(|(file, what)| {
            let path = self.maybe(&["rev-parse", "--git-path", file])?;
            self.dir.join(path).exists().then_some(*what)
        })
    }
}

/// One unsaved file.
#[derive(Debug, PartialEq, Eq)]
pub struct Unsaved {
    pub path: String,
    /// Staged as new, so no commit has it.
    pub added: bool,
}

fn split(out: &[u8]) -> Vec<String> {
    out.split(|b| *b == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}

/// Names as git reads a list of them: a NUL after each.
pub fn list(names: &[String]) -> Vec<u8> {
    names
        .iter()
        .flat_map(|n| n.bytes().chain(std::iter::once(0)))
        .collect()
}
