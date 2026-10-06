//! The conversations Claude Code has kept for a folder, read off the disk.
//!
//! The CLI writes one transcript per conversation into
//! `<config dir>/projects/<the folder's path, spelled with dashes>/`, and that
//! directory is what `claude --resume` lists. So "every conversation for this
//! project that is not archived" is a directory listing: archiving moves a
//! transcript out of that folder (the `archive-session` skill), and a
//! transcript that is not there is not offered.
//!
//! **This is the one place this layer reads a transcript**, against the rule at
//! the top of this crate, and the reason is that nothing else knows the title
//! of a conversation that was started somewhere else. What is taken from one is
//! a name for the row and nothing more: never what was said, and never a status
//! — what a session is doing comes from its hooks, not from its history.
//!
//! **What this relies on, none of it a documented interface** — the directory's
//! name (every character that is not a letter or a digit becomes a dash), the
//! `ai-title` and `custom-title` lines, and the pid registry in
//! `<config dir>/sessions`. Each is read off a build of the CLI and fails the
//! same way when it moves: fewer or plainer rows, never a wrong one. A title
//! that cannot be found falls back to the first thing the person typed, and a
//! conversation with neither is left out rather than shown blank.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// How long a row's name may be. A row is one line of a narrow pane.
const TITLE_CHARS: usize = 60;

/// One conversation.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Found {
    /// The CLI's own id for it — what `--resume` takes.
    pub id: String,
    pub title: String,
    /// Whether a person gave it that name (`/rename`), as against one the CLI
    /// made up or the first thing typed.
    pub named: bool,
    /// When the transcript was last written, in seconds since the epoch.
    pub updated: u64,
    /// The process that has it open, if the CLI's registry names one. Whether
    /// that process is still there is for the caller to ask; this layer holds
    /// no handle to a process and the registry keeps stale entries.
    pub pid: Option<Proc>,
    /// The conversation this one was parked from, when the registry says the
    /// CLI moved another conversation's work into a background job and this is
    /// that job. It is the same conversation continuing under a new id — resuming
    /// forks one — so it is not a second thing to list.
    pub parked_from: Option<String>,
    /// The pids of background jobs the CLI parked this conversation's work in.
    /// A conversation with one running is open somewhere even when its own
    /// process is the one that has gone.
    pub jobs: Vec<Proc>,
}

/// A process the CLI's registry names: its id, and when it started.
///
/// **The id alone is not the process.** An entry the CLI never got to delete
/// (a window closed hard, a crash) keeps naming an id that the system then
/// hands to some unrelated program. The start time is what tells the two
/// apart, and the CLI writes it for exactly that reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    /// The process's creation time as the CLI recorded it (on Windows, a
    /// `FILETIME`). `None` when the entry has none, which is then taken on the
    /// id's word.
    pub start: Option<u64>,
}

/// A title, and whether a person chose it.
type Title = (String, bool);

/// What was worked out about each transcript, and what it was worked out from,
/// so a file that has not been written to is not read again.
#[derive(Default)]
pub struct Cache {
    seen: HashMap<PathBuf, (SystemTime, u64, Option<Title>)>,
}

/// The directory the CLI keeps its state in: `CLAUDE_CONFIG_DIR`, else `.claude`
/// in the home directory. The same answer [`crate::trust::config_file`] gives,
/// for the same reason — the CLI refuses a relative one and so do we.
pub fn config_dir() -> Option<PathBuf> {
    let file = crate::trust::config_file()?;
    // `<dir>/.claude.json` for a configured directory; the home directory's own
    // copy sits beside `.claude`, not in it.
    let dir = file.parent()?;
    if std::env::var("CLAUDE_CONFIG_DIR").is_ok_and(|v| !v.trim().is_empty()) {
        Some(dir.to_path_buf())
    } else {
        Some(dir.join(".claude"))
    }
}

/// A folder's name as the CLI spells it for the directory it keeps that
/// folder's transcripts in.
pub fn slug(folder: &str) -> String {
    folder
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Every conversation kept for `folder`, newest first.
///
/// Nothing found, nothing readable and no config directory at all are all the
/// same answer, an empty list: a project with no history is the ordinary case.
pub fn list(folder: &str, cache: &mut Cache) -> Vec<Found> {
    let Some(config) = config_dir() else {
        return Vec::new();
    };
    list_in(&config, folder, cache)
}

/// The same, against a config directory the caller names.
pub fn list_in(config: &Path, folder: &str, cache: &mut Cache) -> Vec<Found> {
    let Some(dir) = transcripts_dir(config, folder) else {
        return Vec::new();
    };
    let registry = registry(config);
    // The conversation each background job was parked from, by the job's id.
    let parents: HashMap<&str, &Entry> = registry
        .iter()
        .filter_map(|e| Some((e.parked_job.as_deref()?, e)))
        .collect();
    let parent_of = |e: &Entry| e.job.as_deref().and_then(|j| parents.get(j).copied());
    let mut found = Vec::new();
    let mut still_there = Vec::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        let Ok(meta) = entry.metadata() else { continue };
        let (Ok(modified), len) = (meta.modified(), meta.len()) else {
            continue;
        };
        let title = match cache.seen.get(&path) {
            Some((at, size, title)) if *at == modified && *size == len => title.clone(),
            _ => std::fs::read(&path)
                .ok()
                .and_then(|bytes| named_title_of(&String::from_utf8_lossy(&bytes))),
        };
        cache
            .seen
            .insert(path.clone(), (modified, len, title.clone()));
        still_there.push(path);
        let Some((title, named)) = title else {
            continue;
        };
        let own = registry.iter().find(|e| e.id == id);
        found.push(Found {
            pid: own.map(Entry::proc),
            parked_from: own.and_then(parent_of).map(|p| p.id.clone()),
            jobs: registry
                .iter()
                .filter(|e| parent_of(e).is_some_and(|p| p.id == id))
                .map(Entry::proc)
                .collect(),
            id,
            title,
            named,
            updated: modified
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| since.as_secs()),
        });
    }
    // An archived transcript is a file that has gone, and its entry with it.
    cache.seen.retain(|path, _| still_there.contains(path));
    found.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
    found
}

/// Put one conversation away: its transcript, and the folder of tool output
/// beside it, move out of the CLI's `projects` directory into
/// `<config dir>/session-archive/<same folder name>/`, where `--resume` never
/// looks. The same place and the same moves as the `archive-session` skill, so
/// either can restore what the other put away.
///
/// **Nothing is deleted.** If the archive already holds that conversation — it
/// wrote to its old path again after an earlier archive — the new lines are
/// appended to the archived copy, same id and later lines, rather than refusing
/// for ever. `Ok(false)` is a conversation that never saved a transcript: there
/// is nothing to put away.
///
/// The caller is responsible for the conversation not being open: a running
/// CLI would write the transcript again at the path it was moved from.
pub fn archive_in(config: &Path, folder: &str, id: &str) -> std::io::Result<bool> {
    let Some(src_dir) = transcripts_dir(config, folder) else {
        return Ok(false);
    };
    let transcript = src_dir.join(format!("{id}.jsonl"));
    if !transcript.is_file() {
        return Ok(false);
    }
    let name = src_dir.file_name().unwrap_or_default();
    let dst_dir = config.join("session-archive").join(name);
    std::fs::create_dir_all(&dst_dir)?;
    let dst = dst_dir.join(format!("{id}.jsonl"));
    let sidecar = src_dir.join(id);
    if dst.exists() {
        let mut kept = std::fs::read(&dst)?;
        if kept.last().is_some_and(|b| *b != b'\n') {
            kept.push(b'\n');
        }
        kept.extend(std::fs::read(&transcript)?);
        std::fs::write(&dst, kept)?;
        std::fs::remove_file(&transcript)?;
        if sidecar.is_dir() {
            copy_dir(&sidecar, &dst_dir.join(id))?;
            std::fs::remove_dir_all(&sidecar)?;
        }
        return Ok(true);
    }
    if std::fs::rename(&transcript, &dst).is_err() {
        std::fs::copy(&transcript, &dst)?;
        std::fs::remove_file(&transcript)?;
    }
    if sidecar.is_dir() {
        let to = dst_dir.join(id);
        if std::fs::rename(&sidecar, &to).is_err() {
            copy_dir(&sidecar, &to)?;
            std::fs::remove_dir_all(&sidecar)?;
        }
    }
    Ok(true)
}

/// One conversation that has been put away.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Shelved {
    pub id: String,
    pub title: String,
    /// When its transcript was last written, in seconds since the epoch.
    pub updated: u64,
}

/// The conversations put away for `folder`, most recently written first, at
/// most `limit` of them.
///
/// Reads the same place [`archive_in`] writes, so what the `archive-session`
/// skill put away is listed with what the app did. One whose title cannot be
/// found is left out, as in [`list_in`]: a blank row is not something to pick.
pub fn archived_in(config: &Path, folder: &str, limit: usize) -> Vec<Shelved> {
    let Some(dir) = dir_under(&config.join("session-archive"), folder) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let updated = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        found.push((id.to_string(), updated, path));
    }
    // Newest first, and only the newest are read: a title costs a read of the
    // whole transcript.
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    found
        .into_iter()
        .filter_map(|(id, updated, path)| {
            let bytes = std::fs::read(path).ok()?;
            let (title, _) = named_title_of(&String::from_utf8_lossy(&bytes))?;
            Some(Shelved { id, title, updated })
        })
        .take(limit)
        .collect()
}

/// Bring one conversation back: the reverse of [`archive_in`], the transcript
/// and the folder of tool output beside it. `Ok(false)` is one the archive
/// does not hold. Refused, with nothing moved, when the folder `--resume` lists
/// already has a conversation by that id — two copies are not one to choose
/// between, and the later lines of either would be lost to a rename over it.
pub fn unarchive_in(config: &Path, folder: &str, id: &str) -> std::io::Result<bool> {
    // The id becomes part of a path; nothing that is not one conversation's
    // name may.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Ok(false);
    }
    let Some(from_dir) = dir_under(&config.join("session-archive"), folder) else {
        return Ok(false);
    };
    let transcript = from_dir.join(format!("{id}.jsonl"));
    if !transcript.is_file() {
        return Ok(false);
    }
    let to_dir = match transcripts_dir(config, folder) {
        Some(dir) => dir,
        None => config.join("projects").join(slug(folder)),
    };
    let dst = to_dir.join(format!("{id}.jsonl"));
    if dst.exists() {
        return Err(std::io::Error::other(
            "that conversation is already in the project's list",
        ));
    }
    std::fs::create_dir_all(&to_dir)?;
    if std::fs::rename(&transcript, &dst).is_err() {
        std::fs::copy(&transcript, &dst)?;
        std::fs::remove_file(&transcript)?;
    }
    let sidecar = from_dir.join(id);
    if sidecar.is_dir() {
        let to = to_dir.join(id);
        if std::fs::rename(&sidecar, &to).is_err() {
            copy_dir(&sidecar, &to)?;
            std::fs::remove_dir_all(&sidecar)?;
        }
    }
    Ok(true)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)?.flatten() {
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// The directory for `folder`, matched without regard to case where the file
/// system is indifferent to it: a drive letter is spelled `c:` by one program
/// and `C:` by another, and one folder must not be two.
fn transcripts_dir(config: &Path, folder: &str) -> Option<PathBuf> {
    dir_under(&config.join("projects"), folder)
}

/// The same lookup in any directory that keeps one folder per project.
fn dir_under(projects: &Path, folder: &str) -> Option<PathBuf> {
    let want = slug(folder);
    let exact = projects.join(&want);
    if exact.is_dir() {
        return Some(exact);
    }
    if !cfg!(windows) {
        return None;
    }
    std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(&want))
        .map(|e| e.path())
}

/// One line of the CLI's registry of live processes.
struct Entry {
    id: String,
    pid: u32,
    /// `procStart`: when that process started, so a reused id is not mistaken
    /// for it.
    start: Option<u64>,
    /// Set on a background job: its id.
    job: Option<String>,
    /// Set on a process that parked its work in a background job: that job's id.
    parked_job: Option<String>,
}

impl Entry {
    fn proc(&self) -> Proc {
        Proc {
            pid: self.pid,
            start: self.start,
        }
    }
}

/// Every process the CLI's registry says is open, and what it says about each.
fn registry(config: &Path) -> Vec<Entry> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(config.join("sessions"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Some(value) = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        else {
            continue;
        };
        let (Some(id), Some(pid)) = (
            value.get("sessionId").and_then(Value::as_str),
            value
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|p| u32::try_from(p).ok()),
        ) else {
            continue;
        };
        let text_of = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
        all.push(Entry {
            id: id.to_string(),
            pid,
            // Written as a string of digits.
            start: text_of("procStart").and_then(|s| s.parse().ok()),
            job: text_of("jobId"),
            parked_job: text_of("parkedJobId"),
        });
    }
    all
}

/// What to call a conversation, from its transcript: a name the person gave it,
/// else the one the CLI made up, else the first thing they typed.
pub fn title_of(transcript: &str) -> Option<String> {
    named_title_of(transcript).map(|(title, _)| title)
}

/// The same, and whether it is a name a person gave.
pub fn named_title_of(transcript: &str) -> Option<(String, bool)> {
    let mut custom = None;
    let mut generated = None;
    let mut first = None;
    for line in transcript.lines() {
        // Cheap tests first: most lines are a model's reply, and parsing every
        // one of a few megabytes to find three is the slow way round.
        if line.contains("\"custom-title\"") {
            if let Some(t) = string_at(line, "customTitle") {
                custom = Some(t);
            }
        } else if line.contains("\"ai-title\"") {
            if let Some(t) = string_at(line, "aiTitle") {
                generated = Some(t);
            }
        } else if first.is_none()
            && line.contains("\"type\":\"user\"")
            && !line.contains("\"isMeta\":true")
            && !line.contains("\"isSidechain\":true")
        {
            first = typed(line);
        }
    }
    let named = custom.is_some();
    custom
        .or(generated)
        .or(first)
        .map(|t| (one_line(&t), named))
}

fn string_at(line: &str, key: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// What a person typed, from one `user` line. A line that is a slash command or
/// the CLI's own bookkeeping starts with `<` and is not what the conversation
/// is about.
fn typed(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    let content = value.get("message")?.get("content")?;
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .find_map(|b| b.get("text").and_then(Value::as_str))?
            .to_string(),
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty() && !text.starts_with('<')).then(|| text.to_string())
}

fn one_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= TITLE_CHARS {
        return flat;
    }
    let cut: String = flat.chars().take(TITLE_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(text: &str) -> String {
        format!(
            r#"{{"type":"user","message":{{"role":"user","content":{}}}}}"#,
            serde_json::to_string(text).unwrap()
        )
    }

    #[test]
    fn a_folder_is_spelled_with_dashes_the_way_the_cli_spells_it() {
        assert_eq!(
            slug(r"C:\Users\Josh\Desktop\Workflow"),
            "C--Users-Josh-Desktop-Workflow"
        );
        assert_eq!(
            slug(r"C:\Users\Josh\Mendix\Titan Time\main"),
            "C--Users-Josh-Mendix-Titan-Time-main"
        );
        assert_eq!(slug("/home/josh/app.v2"), "-home-josh-app-v2");
    }

    #[test]
    fn what_the_person_called_it_wins_over_what_the_cli_made_up() {
        let t = [
            user("fix the thing"),
            r#"{"type":"ai-title","aiTitle":"Fixing the thing"}"#.to_string(),
            r#"{"type":"custom-title","customTitle":"The thing"}"#.to_string(),
        ]
        .join("\n");
        assert_eq!(title_of(&t).as_deref(), Some("The thing"));
    }

    #[test]
    fn the_last_generated_title_is_the_one_used() {
        let t = [
            r#"{"type":"ai-title","aiTitle":"Early guess"}"#,
            r#"{"type":"ai-title","aiTitle":"Better name"}"#,
        ]
        .join("\n");
        assert_eq!(title_of(&t).as_deref(), Some("Better name"));
    }

    #[test]
    fn with_no_title_it_is_the_first_thing_typed_and_not_a_slash_command() {
        let t = [
            user("<command-name>/clear</command-name>"),
            user("  add a dark mode\nplease "),
            user("and another thing"),
        ]
        .join("\n");
        assert_eq!(title_of(&t).as_deref(), Some("add a dark mode please"));
    }

    #[test]
    fn a_conversation_nobody_typed_into_has_no_title_and_so_no_row() {
        let t = [
            r#"{"type":"mode","mode":"normal"}"#.to_string(),
            user("<local-command-caveat>x</local-command-caveat>"),
        ]
        .join("\n");
        assert_eq!(title_of(&t), None);
    }

    #[test]
    fn a_long_title_is_cut_to_a_line() {
        let t = title_of(&user(&"word ".repeat(40))).expect("a title");
        assert!(t.chars().count() <= TITLE_CHARS, "{t}");
        assert!(t.ends_with('…'));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-conv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn archiving_moves_the_transcript_and_its_folder_and_lists_it_no_more() {
        let config = scratch("archive");
        let folder = r"C:\work\app";
        let dir = config.join("projects").join(slug(folder));
        std::fs::create_dir_all(dir.join("aaa").join("tool-results")).unwrap();
        std::fs::write(dir.join("aaa.jsonl"), "one\n").unwrap();
        std::fs::write(dir.join("aaa").join("tool-results").join("x"), "out").unwrap();
        std::fs::write(dir.join("bbb.jsonl"), "keep\n").unwrap();

        assert!(archive_in(&config, folder, "aaa").unwrap());
        let put = config.join("session-archive").join(slug(folder));
        assert!(put.join("aaa.jsonl").is_file());
        assert!(put.join("aaa").join("tool-results").join("x").is_file());
        assert!(!dir.join("aaa.jsonl").exists() && !dir.join("aaa").exists());
        assert!(dir.join("bbb.jsonl").is_file(), "and nothing else moves");

        // It wrote to its old path again: the new lines join the archived ones.
        std::fs::write(dir.join("aaa.jsonl"), "two\n").unwrap();
        assert!(archive_in(&config, folder, "aaa").unwrap());
        assert_eq!(
            std::fs::read_to_string(put.join("aaa.jsonl")).unwrap(),
            "one\ntwo\n"
        );

        assert!(
            !archive_in(&config, folder, "never-saved").unwrap(),
            "nothing to put away is not an error"
        );
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn put_away_conversations_are_listed_newest_first_and_come_back_whole() {
        let config = scratch("unarchive");
        let folder = r"C:\work\app";
        let put = config.join("session-archive").join(slug(folder));
        std::fs::create_dir_all(put.join("aaa").join("tool-results")).unwrap();
        std::fs::write(put.join("aaa.jsonl"), user("first")).unwrap();
        std::fs::write(put.join("aaa").join("tool-results").join("x"), "out").unwrap();
        std::fs::write(put.join("bbb.jsonl"), user("second")).unwrap();
        std::fs::write(put.join("empty.jsonl"), r#"{"type":"mode"}"#).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options()
            .write(true)
            .open(put.join("bbb.jsonl"))
            .unwrap()
            .set_modified(later)
            .unwrap();

        let listed = archived_in(&config, folder, 10);
        let ids: Vec<_> = listed.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["bbb", "aaa"], "newest first, untitled left out");
        assert_eq!(
            archived_in(&config, folder, 1).len(),
            1,
            "and no more than asked"
        );
        assert!(archived_in(&config, r"C:\work\other", 10).is_empty());

        assert!(unarchive_in(&config, folder, "aaa").unwrap());
        let kept = config.join("projects").join(slug(folder));
        assert!(kept.join("aaa.jsonl").is_file());
        assert!(kept.join("aaa").join("tool-results").join("x").is_file());
        assert!(!put.join("aaa.jsonl").exists() && !put.join("aaa").exists());
        assert!(put.join("bbb.jsonl").is_file(), "and nothing else moves");

        // Put away again, it is the same file going the other way.
        assert!(archive_in(&config, folder, "aaa").unwrap());
        assert!(put.join("aaa.jsonl").is_file());

        assert!(!unarchive_in(&config, folder, "never-kept").unwrap());
        assert!(
            !unarchive_in(&config, folder, "..").unwrap(),
            "an id is not a path"
        );

        // A copy already in the list is not written over.
        std::fs::write(kept.join("bbb.jsonl"), "live").unwrap();
        assert!(unarchive_in(&config, folder, "bbb").is_err());
        assert!(put.join("bbb.jsonl").is_file());
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn archived_ones_are_not_listed_and_live_ones_say_who_has_them() {
        let config = scratch("list");
        let folder = r"C:\work\app";
        let kept = config.join("projects").join(slug(folder));
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("aaa.jsonl"), user("first")).unwrap();
        std::fs::write(kept.join("bbb.jsonl"), user("second")).unwrap();
        std::fs::write(kept.join("empty.jsonl"), r#"{"type":"mode"}"#).unwrap();
        std::fs::create_dir_all(config.join("sessions")).unwrap();
        std::fs::write(
            config.join("sessions").join("77.json"),
            r#"{"pid":77,"sessionId":"bbb"}"#,
        )
        .unwrap();

        let mut cache = Cache::default();
        let mut now: Vec<_> = list_in(&config, folder, &mut cache)
            .into_iter()
            .map(|f| (f.id, f.title, f.pid.map(|p| p.pid)))
            .collect();
        now.sort();
        assert_eq!(
            now,
            [
                ("aaa".to_string(), "first".to_string(), None),
                ("bbb".to_string(), "second".to_string(), Some(77)),
            ]
        );

        // Archiving is moving the file out; it is gone from the next listing.
        std::fs::remove_file(kept.join("aaa.jsonl")).unwrap();
        let after = list_in(&config, folder, &mut cache);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, "bbb");
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn a_job_parked_from_a_conversation_says_so_and_the_parent_says_it_has_one() {
        let config = scratch("parked");
        let folder = r"C:\work\app";
        let kept = config.join("projects").join(slug(folder));
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("parent.jsonl"), user("the original")).unwrap();
        std::fs::write(kept.join("child.jsonl"), user("the original")).unwrap();
        std::fs::write(kept.join("other.jsonl"), user("unrelated")).unwrap();
        std::fs::create_dir_all(config.join("sessions")).unwrap();
        // What the CLI wrote: the process that parked its work, and the
        // background job it parked it in.
        std::fs::write(
            config.join("sessions").join("10.json"),
            r#"{"pid":10,"sessionId":"parent","parkedJobId":"job1"}"#,
        )
        .unwrap();
        std::fs::write(
            config.join("sessions").join("20.json"),
            r#"{"pid":20,"sessionId":"child","jobId":"job1","kind":"bg"}"#,
        )
        .unwrap();

        let all = list_in(&config, folder, &mut Cache::default());
        let get = |id: &str| all.iter().find(|f| f.id == id).expect("listed").clone();
        assert_eq!(get("child").parked_from.as_deref(), Some("parent"));
        assert_eq!(get("parent").parked_from, None);
        assert_eq!(
            get("parent").jobs.iter().map(|p| p.pid).collect::<Vec<_>>(),
            [20]
        );
        assert_eq!(get("other").parked_from, None);
        assert!(get("other").jobs.is_empty());
        let _ = std::fs::remove_dir_all(&config);
    }

    #[test]
    fn a_folder_with_no_history_is_an_empty_list() {
        let config = scratch("none");
        assert!(list_in(&config, r"C:\nowhere", &mut Cache::default()).is_empty());
        let _ = std::fs::remove_dir_all(&config);
    }
}
