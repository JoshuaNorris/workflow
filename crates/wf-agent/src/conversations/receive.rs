//! Taking in a conversation that arrived from another machine (M3.29).
//!
//! The same conversation may have been here before: moved away, and so put away
//! here, then carried on elsewhere. What is here is then an earlier part of
//! what arrived, and gives way to it. Anything else by the same id has lines
//! the other does not, and the two cannot be made one.

use std::path::{Path, PathBuf};

use super::{dir_under, slug, transcripts_dir};

/// The directory a folder's conversations are kept in, whether or not there
/// are any yet.
pub fn dir_for(config: &Path, folder: &str) -> PathBuf {
    transcripts_dir(config, folder).unwrap_or_else(|| config.join("projects").join(slug(folder)))
}

fn put_away(config: &Path, folder: &str, id: &str) -> Option<PathBuf> {
    let dir = dir_under(&config.join("session-archive"), folder)?;
    Some(dir.join(format!("{id}.jsonl"))).filter(|p| p.is_file())
}

/// Whether some of a transcript has nothing anyone said in it. The CLI writes
/// notes of its own at the end when it closes, after a copy was taken.
pub fn only_notes(lines: &[u8]) -> bool {
    !String::from_utf8_lossy(lines)
        .lines()
        .any(|l| l.contains("\"type\":\"user\"") || l.contains("\"type\":\"assistant\""))
}

/// Whether `new` is `old` carried on.
fn carries_on(old: &[u8], new: &[u8]) -> bool {
    let same = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    // Back to a whole line: the two may part in the middle of one.
    let line = old[..same]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |n| n + 1);
    let rest = if same == old.len() {
        &[][..]
    } else {
        &old[line..]
    };
    only_notes(rest)
}

/// Whether the conversation that arrived may be put here.
pub fn can_receive(config: &Path, folder: &str, id: &str, new: &[u8]) -> std::io::Result<bool> {
    let listed = dir_for(config, folder).join(format!("{id}.jsonl"));
    for old in [Some(listed), put_away(config, folder, id)]
        .into_iter()
        .flatten()
    {
        if old.is_file() && !carries_on(&std::fs::read(&old)?, new) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Put the conversation that arrived in the folder's list. The caller has
/// asked [`can_receive`] first.
pub fn receive(config: &Path, folder: &str, id: &str, new: &[u8]) -> std::io::Result<()> {
    if let Some(old) = put_away(config, folder, id) {
        // Out of the archive, with what was kept beside it. Left there, it
        // would be added to itself the next time this is put away.
        if !super::unarchive_in(config, folder, id).unwrap_or(false) {
            std::fs::remove_file(old)?;
        }
    }
    let dir = dir_for(config, folder);
    std::fs::create_dir_all(&dir)?;
    let beside = dir.join(format!("{id}.arriving"));
    std::fs::write(&beside, new)?;
    std::fs::rename(&beside, dir.join(format!("{id}.jsonl")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_comes_back_over_its_earlier_self_and_no_other() {
        let config = std::env::temp_dir().join(format!("wf-receive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&config);
        let said = |t: &str| format!("{{\"type\":\"user\",\"t\":\"{t}\"}}\n");
        let first = said("one");
        let folder = "/w/app";
        receive(&config, folder, "id", first.as_bytes()).unwrap();
        super::super::archive_in(&config, folder, "id").unwrap();
        // The CLI's own note as it closed, which the other machine never saw.
        let kept = put_away(&config, folder, "id").unwrap();
        std::fs::write(&kept, format!("{first}{{\"type\":\"last-prompt\"}}\n")).unwrap();

        let more = first.clone() + &said("two");
        assert!(can_receive(&config, folder, "id", more.as_bytes()).unwrap());
        receive(&config, folder, "id", more.as_bytes()).unwrap();
        assert!(put_away(&config, folder, "id").is_none());
        let listed = dir_for(&config, folder).join("id.jsonl");
        assert_eq!(std::fs::read_to_string(&listed).unwrap(), more);

        let other = first + &said("three");
        assert!(!can_receive(&config, folder, "id", other.as_bytes()).unwrap());
        let _ = std::fs::remove_dir_all(&config);
    }
}
