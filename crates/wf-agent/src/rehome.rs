//! Taking a folder's conversations with it when the folder moves.
//!
//! The CLI keeps a folder's transcripts, and its memory, in a directory named
//! after the folder's path ([`crate::conversations::slug`]), under `projects`
//! in each account's config directory — and the ones put away under
//! `session-archive`, by the same name. Nothing else records which folder they
//! belong to. A folder moved without its directories being renamed has, as far
//! as the CLI and this app can tell, no history at all, and the history it had
//! is listed under a folder that no longer exists.
//!
//! **What is renamed.** The folder's own directory, and the directory of every
//! folder *inside* it that has conversations of its own — a checkout cut under
//! `.worktrees`, a subfolder somebody once started `claude` in. Those are found
//! by name and then **confirmed by a transcript**, because a slug is lossy:
//! `C:\code\app` and `C:\code\app-old` both begin `C--code-app-`, and a rename
//! by name alone would carry a sibling's history off with this one. A
//! directory whose transcripts do not say they were started under the folder
//! is left where it is.
//!
//! **Nothing is renamed until all of it can be.** [`plan`] looks first and
//! refuses if any new name is already taken, and [`apply`] puts back whatever
//! it had done if one rename fails part way, so a move is all of it or none.

use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::conversations::slug;

/// The directories under a config directory that are named after a folder.
const KEPT_UNDER: [&str; 2] = ["projects", "session-archive"];

/// How far into a transcript to look for the folder it was started in. The CLI
/// writes it on every line; the first few are summaries that may not carry it.
const LOOK: usize = 50;

/// One directory to rename.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Rename {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// What has to be renamed under `config` for `old`'s conversations to follow
/// it to `new`. Empty when it has none.
///
/// Refused, with nothing touched, when a directory one of them would be renamed
/// to is already there: two folders' histories in one directory cannot be
/// told apart again.
pub fn plan(config: &Path, old: &Path, new: &Path) -> io::Result<Vec<Rename>> {
    let old_text = old.to_string_lossy();
    let old_slug = slug(&old_text);
    let mut renames = Vec::new();
    for kept in KEPT_UNDER {
        let under = config.join(kept);
        let Ok(entries) = std::fs::read_dir(&under) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let to = if same_name(&name, &old_slug) {
                slug(&new.to_string_lossy())
            } else if starts_with_name(&name, &format!("{old_slug}-")) {
                match started_in(&entry.path()).and_then(|cwd| inside(&cwd, &old_text, &name)) {
                    Some(rest) => slug(&format!("{}{rest}", new.to_string_lossy())),
                    None => continue,
                }
            } else {
                continue;
            };
            if same_name(&name, &to) {
                continue;
            }
            let to = under.join(to);
            if to.exists() {
                return Err(io::Error::other(format!(
                    "conversations are already kept at {}, and two folders' \
                     conversations in one place could not be told apart again",
                    to.display()
                )));
            }
            renames.push(Rename {
                from: entry.path(),
                to,
            });
        }
    }
    Ok(renames)
}

/// Do the renames, in order. If one fails, the ones already done are put
/// back and the failure is returned, so the directories end as they began.
pub fn apply(renames: &[Rename]) -> io::Result<()> {
    for (done, rename) in renames.iter().enumerate() {
        if let Err(e) = std::fs::rename(&rename.from, &rename.to) {
            undo(&renames[..done]);
            return Err(io::Error::new(
                e.kind(),
                format!(
                    "could not move the conversations at {}: {e}",
                    rename.from.display()
                ),
            ));
        }
    }
    Ok(())
}

/// Put renames back, last first. Best effort: this is already the way out of
/// something that failed, and what cannot go back stays where it was put,
/// which loses nothing.
pub fn undo(renames: &[Rename]) {
    for rename in renames.iter().rev() {
        let _ = std::fs::rename(&rename.to, &rename.from);
    }
}

/// The folder the conversations in `dir` were started in, as one of its
/// transcripts says.
fn started_in(dir: &Path) -> Option<String> {
    let transcript = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.path().extension().is_some_and(|x| x == "jsonl") && e.path().is_file())?;
    let file = std::fs::File::open(transcript.path()).ok()?;
    BufReader::new(file)
        .lines()
        .take(LOOK)
        .map_while(Result::ok)
        .find_map(|line| {
            let value: Value = serde_json::from_str(&line).ok()?;
            value.get("cwd")?.as_str().map(str::to_string)
        })
}

/// What follows `old` in `cwd`, when `cwd` is inside it and is the folder the
/// directory called `name` was named after.
fn inside(cwd: &str, old: &str, name: &str) -> Option<String> {
    if !same_name(&slug(cwd), name) {
        return None;
    }
    let (c, o) = (level(cwd), level(old));
    let o = o.trim_end_matches('/');
    if c.len() <= o.len() || !c.starts_with(o) || c.as_bytes()[o.len()] != b'/' {
        return None;
    }
    // Levelling changes no lengths, so the rest can be taken from the path as
    // it was written.
    Some(cwd[o.len()..].to_string())
}

/// A path with its separators made one kind, and on Windows its case made
/// one too — ASCII only, so no byte moves.
fn level(path: &str) -> String {
    let text = path.replace('\\', "/");
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

/// Whether two directory names are the same name to this file system.
fn same_name(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn starts_with_name(name: &str, prefix: &str) -> bool {
    name.len() > prefix.len() && same_name(&name[..prefix.len()], prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config directory of our own, emptied first.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-rehome-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        dir
    }

    /// Conversations for `folder`, under `kept`, with one transcript that says
    /// where it was started.
    fn conversations(config: &Path, kept: &str, folder: &str) -> PathBuf {
        let dir = config.join(kept).join(slug(folder));
        std::fs::create_dir_all(&dir).expect("a conversations directory");
        let line = serde_json::json!({ "type": "user", "cwd": folder });
        std::fs::write(dir.join("a.jsonl"), format!("{line}\n")).expect("a transcript");
        dir
    }

    fn root() -> &'static str {
        if cfg!(windows) {
            r"C:\code"
        } else {
            "/code"
        }
    }

    fn at(rest: &str) -> String {
        let sep = if cfg!(windows) { "\\" } else { "/" };
        format!("{}{sep}{}", root(), rest.replace('/', sep))
    }

    #[test]
    fn a_folders_own_conversations_and_archive_follow_it() {
        let config = scratch("own");
        conversations(&config, "projects", &at("app"));
        conversations(&config, "session-archive", &at("app"));
        let renames = plan(&config, Path::new(&at("app")), Path::new(&at("work/app"))).unwrap();
        assert_eq!(renames.len(), 2, "{renames:?}");
        apply(&renames).unwrap();
        for kept in KEPT_UNDER {
            assert!(config.join(kept).join(slug(&at("work/app"))).is_dir());
            assert!(!config.join(kept).join(slug(&at("app"))).exists());
        }
    }

    #[test]
    fn a_folder_inside_it_follows_and_a_sibling_with_a_longer_name_stays() {
        let config = scratch("inside");
        conversations(&config, "projects", &at("app/.worktrees/wt-1"));
        conversations(&config, "projects", &at("app-old"));
        let renames = plan(&config, Path::new(&at("app")), Path::new(&at("work/app"))).unwrap();
        assert_eq!(renames.len(), 1, "{renames:?}");
        apply(&renames).unwrap();
        let projects = config.join("projects");
        assert!(projects
            .join(slug(&at("work/app/.worktrees/wt-1")))
            .is_dir());
        assert!(
            projects.join(slug(&at("app-old"))).is_dir(),
            "the sibling stayed"
        );
    }

    #[test]
    fn a_name_that_is_already_taken_is_refused_before_anything_moves() {
        let config = scratch("taken");
        let own = conversations(&config, "projects", &at("app"));
        conversations(&config, "projects", &at("work/app"));
        let e = plan(&config, Path::new(&at("app")), Path::new(&at("work/app")))
            .expect_err("the new name is taken");
        assert!(e.to_string().contains("already kept"), "{e}");
        assert!(own.is_dir(), "nothing moved");
    }

    #[test]
    fn a_rename_that_fails_puts_back_the_ones_before_it() {
        let config = scratch("undo");
        let first = conversations(&config, "projects", &at("app"));
        let renames = vec![
            Rename {
                from: first.clone(),
                to: config.join("projects").join("moved"),
            },
            Rename {
                from: config.join("projects").join("not-there"),
                to: config.join("projects").join("anywhere"),
            },
        ];
        apply(&renames).expect_err("the second cannot be renamed");
        assert!(first.is_dir(), "the first was put back");
        assert!(!config.join("projects").join("moved").exists());
    }

    #[test]
    fn a_folder_with_no_conversations_has_nothing_to_rename() {
        let config = scratch("none");
        let renames = plan(&config, Path::new(&at("app")), Path::new(&at("work/app"))).unwrap();
        assert!(renames.is_empty());
    }
}
