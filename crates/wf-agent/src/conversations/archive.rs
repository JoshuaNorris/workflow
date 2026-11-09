//! Putting a conversation away and bringing it back.
//!
//! Both are moves between the CLI's `projects` directory and
//! `<config dir>/session-archive/`, the one place `--resume` never looks. Split
//! from the reading side (`conversations.rs`) to keep each file readable; the
//! functions are re-exported there, so callers still say `conversations::archive_in`.

use std::path::Path;
use std::time::UNIX_EPOCH;

use super::{agent_of, dir_under, named_title_of, slug, transcripts_dir};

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
///
/// Only the ones that ran as `agent` — empty for the CLI's plain self — since
/// an agent's project lists that agent's conversations and no others.
pub fn archived_in(config: &Path, folder: &str, agent: &str, limit: usize) -> Vec<Shelved> {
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
            let text = String::from_utf8_lossy(&bytes);
            if agent_of(&text).unwrap_or_default() != agent {
                return None;
            }
            let (title, _) = named_title_of(&text)?;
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
