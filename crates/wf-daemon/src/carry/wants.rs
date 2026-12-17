//! Which files a conversation made or changed, read off its transcript.
//!
//! The editing tools name the file they changed, so those are known. A command
//! does not: `cp a b` is only text. So a file a command **names** counts when
//! it has been written to since the conversation began, which is as near as
//! anyone can get from outside. It is a guess and it can miss one — a script
//! that writes a file it never names — and a checkout's unsaved work does not
//! depend on it, because git knows that ([`super::repo`]).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// The tools that change the file they name.
const EDITS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];

/// Inputs that are a file's contents rather than words about files.
const CONTENTS: [&str; 5] = ["content", "new_string", "old_string", "new_source", "edits"];

/// The largest file taken on a command's word alone.
pub const LARGEST: u64 = 200 * 1024 * 1024;

#[derive(Default, Debug)]
pub struct Wants {
    /// Changed by an editing tool. Some may be gone since.
    pub edited: BTreeSet<PathBuf>,
    /// Named by a command, and written to since the conversation began.
    pub named: BTreeSet<PathBuf>,
    /// Every folder it worked from.
    pub folders: BTreeSet<PathBuf>,
    /// Everything its tools were told, spelled one way, to look a folder up in.
    said: String,
}

impl Wants {
    /// Read a transcript, and the subagents' kept beside it.
    pub fn read(transcript: &Path, beside: &Path, home: &Path) -> Wants {
        let mut wants = Wants::default();
        let mut texts = vec![transcript.to_path_buf()];
        walk(beside, &mut |path| {
            if path.extension().is_some_and(|e| e == "jsonl") {
                texts.push(path.to_path_buf());
            }
        });
        let mut began = None;
        let mut tokens = HashSet::new();
        for text in texts {
            let Ok(bytes) = std::fs::read(&text) else {
                continue;
            };
            for line in String::from_utf8_lossy(&bytes).lines() {
                let Ok(line) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                let at = line.get("timestamp").and_then(Value::as_str).and_then(when);
                began = match (began, at) {
                    (Some(a), Some(b)) => Some(u64::min(a, b)),
                    (a, b) => a.or(b),
                };
                wants.line(&line, home, &mut tokens);
            }
        }
        let began = began.map(|t| UNIX_EPOCH + Duration::from_secs(t));
        wants.named = tokens
            .into_iter()
            .filter(|path| !wants.edited.contains(path) && written_since(path, began))
            .collect();
        wants
    }

    fn line(&mut self, line: &Value, home: &Path, tokens: &mut HashSet<PathBuf>) {
        let folder = line.get("cwd").and_then(Value::as_str).map(PathBuf::from);
        if let Some(folder) = &folder {
            if self.folders.insert(folder.clone()) {
                self.hear(&folder.to_string_lossy());
            }
        }
        let folder = folder.unwrap_or_default();
        let blocks = line.get("message").and_then(|m| m.get("content"));
        for block in blocks.and_then(Value::as_array).into_iter().flatten() {
            if block.get("type").and_then(Value::as_str) != Some("tool_use") {
                continue;
            }
            let Some(input) = block.get("input") else {
                continue;
            };
            let name = block.get("name").and_then(Value::as_str);
            if name.is_some_and(|n| EDITS.contains(&n)) {
                let path = ["file_path", "notebook_path"]
                    .iter()
                    .find_map(|key| input.get(key)?.as_str());
                if let Some(path) = path.and_then(|p| native(p, &folder, home)) {
                    self.hear(&path.to_string_lossy());
                    self.edited.insert(path);
                }
                continue;
            }
            let mut words = Vec::new();
            strings(input, &mut words);
            for text in words {
                self.hear(text);
                for word in pieces(text) {
                    if let Some(path) = native(word, &folder, home) {
                        tokens.insert(path);
                    }
                }
            }
        }
    }

    fn hear(&mut self, text: &str) {
        self.said.push_str(&level(text));
        self.said.push('\n');
    }

    /// Whether anything its tools were told names this folder.
    pub fn mentions(&self, folder: &Path) -> bool {
        let want = level(&folder.to_string_lossy());
        self.said.match_indices(&want).any(|(at, _)| {
            let next = self.said[at + want.len()..].chars().next();
            next.is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '-' | '_' | '.' | ' '))
        })
    }
}

/// One spelling, to look for one path in text that writes it several ways:
/// `C:\a`, `C:/a` and Git Bash's `/c/a`.
fn level(text: &str) -> String {
    let text = text.replace("\\\\", "/").replace('\\', "/");
    if !cfg!(windows) {
        return text;
    }
    let text = text.to_lowercase();
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let before = i.checked_sub(1).map(|b| chars[b]);
        let starts = before.is_none_or(|c| !c.is_alphanumeric() && !matches!(c, '/' | '.' | ':'));
        match chars[i..] {
            ['/', drive, '/', ..] if starts && drive.is_ascii_alphabetic() => {
                out.push(drive);
                out.push_str(":/");
                i += 3;
            }
            _ => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// A path as this machine writes one, from however a tool was told it.
/// `None` for one on another computer: looking there can wait for ever.
pub fn native(text: &str, folder: &Path, home: &Path) -> Option<PathBuf> {
    let text = text.trim();
    if text.len() < 3 || text.contains(['\n', '\0', '*', '?']) {
        return None;
    }
    if text.starts_with("//") || text.starts_with("\\\\") {
        return None;
    }
    if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
        return Some(tidy(&home.join(rest)));
    }
    let drive: Vec<char> = text.chars().take(3).collect();
    let path = match drive[..] {
        ['/', d, '/'] if cfg!(windows) && d.is_ascii_alphabetic() => {
            PathBuf::from(format!("{}:/{}", d.to_ascii_uppercase(), &text[3..]))
        }
        _ => PathBuf::from(text),
    };
    if path.is_absolute() {
        return Some(tidy(&path));
    }
    let bare = text.starts_with('/') || !text.contains(['.', '/', '\\']);
    (!bare && folder.is_absolute()).then(|| tidy(&folder.join(path)))
}

/// Spelled the platform's way, with `.` and `..` worked out, touching no disk.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

fn strings<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
    match value {
        Value::String(s) => out.push(s),
        Value::Array(all) => all.iter().for_each(|v| strings(v, out)),
        Value::Object(all) => all
            .iter()
            .filter(|(key, _)| !CONTENTS.contains(&key.as_str()))
            .for_each(|(_, v)| strings(v, out)),
        _ => {}
    }
}

/// The pieces of a command that could be a path: each quoted part whole, for a
/// path with spaces, and each word.
fn pieces(text: &str) -> impl Iterator<Item = &str> {
    let quoted = text.split(['"', '\'', '`', '\n']);
    let words = text.split(|c: char| c.is_whitespace() || "\"'`=;<>|&(),".contains(c));
    quoted.chain(words).filter(|p| p.len() < 400)
}

fn written_since(path: &Path, began: Option<SystemTime>) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    meta.is_file()
        && match (meta.modified(), began) {
            (Ok(written), Some(began)) => written >= began,
            _ => false,
        }
}

/// `2026-12-17T11:33:00.000Z` as seconds since the epoch.
fn when(text: &str) -> Option<u64> {
    let n = |range: std::ops::Range<usize>| text.get(range)?.parse::<u32>().ok();
    let days = wf_core::clock::days_from_civil(i64::from(n(0..4)?), n(5..7)?, n(8..10)?);
    let seconds = i64::from(n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?);
    u64::try_from(days * 86_400 + seconds).ok()
}

/// Every file under `dir`, links not followed.
pub fn walk(dir: &Path, each: &mut dyn FnMut(&Path)) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk(&entry.path(), each),
            Ok(kind) if kind.is_file() => each(&entry.path()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, input: &Value, folder: &Path) -> String {
        serde_json::json!({
            "type": "assistant", "cwd": folder, "timestamp": "2020-01-01T00:00:00.000Z",
            "message": {"content": [{"type": "tool_use", "name": name, "input": input}]}
        })
        .to_string()
    }

    #[test]
    fn what_was_edited_and_what_a_command_wrote_are_found_and_what_it_read_is_not() {
        let dir = std::env::temp_dir().join(format!("wf-wants-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("my app/main")).unwrap();
        let file = |name: &str| {
            let path = dir.join(name);
            std::fs::write(&path, "x").unwrap();
            tidy(&path)
        };
        let (edited, made, old) = (file("edited.md"), file("made by me.csv"), file("old.txt"));
        let long_ago = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let opened = std::fs::File::options().write(true).open(&old).unwrap();
        opened.set_modified(long_ago).unwrap();
        let app = dir.join("my app");
        let command = format!(
            "cat {} > \"{}\"; ls '{}'",
            old.display(),
            made.display(),
            app.join("main").display()
        );
        let transcript = dir.join("t.jsonl");
        let lines = [
            tool(
                "Edit",
                &serde_json::json!({"file_path": "edited.md", "new_string": "y"}),
                &dir,
            ),
            tool("Bash", &serde_json::json!({ "command": command }), &dir),
        ];
        std::fs::write(&transcript, lines.join("\n")).unwrap();

        let wants = Wants::read(&transcript, &dir.join("none"), &dir);
        assert_eq!(wants.edited, BTreeSet::from([edited]));
        assert_eq!(wants.named, BTreeSet::from([made]));
        assert!(wants.mentions(&app.join("main")));
        assert!(!wants.mentions(&app.join("mai")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_time_is_read() {
        assert_eq!(when("1970-01-02T00:00:01.5Z"), Some(86_401));
        assert_eq!(when("soon"), None);
    }

    #[cfg(windows)]
    #[test]
    fn git_bash_spells_a_drive_its_own_way() {
        let home = Path::new("C:\\Users\\x");
        let at = |t| native(t, Path::new("C:\\w"), home);
        assert_eq!(at("/c/w/a.txt"), Some(PathBuf::from("C:\\w\\a.txt")));
        assert_eq!(at("~/a.txt"), Some(PathBuf::from("C:\\Users\\x\\a.txt")));
        assert_eq!(at("//server/share/a"), None);
        assert_eq!(level("cd /c/Mendix/App"), "cd c:/mendix/app");
        assert_eq!(level("http://x/c/y"), "http://x/c/y");
    }
}
