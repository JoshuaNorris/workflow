//! `carry said`: the last things said in a session, read off its transcript on
//! the machine it is on.
//!
//! The transcript and not the screen, because showing a screen is attaching to
//! it: that resizes it under whoever is looking, marks it as read and counts
//! as the person's time.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use wf_agent::conversations::dir_for;
use wf_core::proto::EntityId;

use super::{fail, kept};

/// The longest one message is given back as. The end is kept, because that is
/// where a reply says what it came to.
const LONGEST: usize = 6_000;
/// The most messages given at once.
const MOST: usize = 30;

#[derive(Serialize, Deserialize)]
pub struct Said {
    pub session: EntityId,
    /// The checkout it runs in, when that is not the project's own folder.
    pub folder: Option<String>,
    pub count: usize,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saying {
    /// Oldest first.
    pub messages: Vec<Message>,
    /// The last tool it used, if that came after the last thing it said.
    pub doing: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// `user` or `assistant`.
    pub from: String,
    pub text: String,
}

pub fn said(asked: &Said) -> io::Result<Saying> {
    let kept = kept::of(asked.session)?;
    let config = Path::new(&kept.config);
    let name = format!("{}.jsonl", kept.conversation);
    let found = asked
        .folder
        .iter()
        .chain([&kept.folder])
        .map(|folder| dir_for(config, folder).join(&name))
        .find(|path| path.is_file());
    let Some(path) = found else {
        return fail("nothing has been said in it yet");
    };
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    Ok(read(&text, asked.count.clamp(1, MOST)))
}

fn read(transcript: &str, count: usize) -> Saying {
    let mut said = Saying::default();
    for line in transcript.lines().rev() {
        let kind = |kind: &str| line.contains(&format!("\"type\":\"{kind}\""));
        if !(kind("user") || kind("assistant")) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let is = |key: &str| value[key] == Value::Bool(true);
        let Some(from @ ("user" | "assistant")) = value["type"].as_str() else {
            continue;
        };
        if is("isSidechain") || is("isMeta") {
            continue;
        }
        let content = &value["message"]["content"];
        if said.messages.is_empty() && said.doing.is_none() {
            said.doing = tool(content);
        }
        let text = words(content);
        if text.is_empty() {
            continue;
        }
        said.messages.push(Message {
            from: from.to_string(),
            text: end_of(&text),
        });
        if said.messages.len() == count {
            break;
        }
    }
    said.messages.reverse();
    said
}

fn words(content: &Value) -> String {
    let blocks = match content {
        Value::String(text) => return text.trim().to_string(),
        Value::Array(blocks) => blocks,
        _ => return String::new(),
    };
    let texts: Vec<&str> = blocks
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect();
    texts.join("\n").trim().to_string()
}

/// The last tool a reply uses, with the one detail that says what for.
fn tool(content: &Value) -> Option<String> {
    let used = content
        .as_array()?
        .iter()
        .rfind(|block| block["type"] == "tool_use")?;
    let name = used["name"].as_str()?;
    let about = ["description", "file_path", "command", "pattern", "url"]
        .iter()
        .find_map(|key| used["input"][key].as_str());
    Some(match about {
        Some(about) => {
            let about: String = about.chars().take(200).collect();
            format!("{name}: {about}")
        }
        None => name.to_string(),
    })
}

fn end_of(text: &str) -> String {
    let over = text.chars().count().saturating_sub(LONGEST);
    if over == 0 {
        return text.to_string();
    }
    let kept: String = text.chars().skip(over).collect();
    format!("[{over} characters left out]…{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_things_said_are_read_without_tools_notes_or_subagents() {
        let lines = [
            r#"{"type":"user","message":{"content":"first"}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"on it"}]}}"#,
            r#"{"type":"user","isMeta":true,"message":{"content":"a note"}}"#,
            r#"{"type":"user","message":{"content":"second"}}"#,
            r#"{"type":"assistant","isSidechain":true,"message":{"content":[{"type":"text","text":"sub"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"ls","description":"List"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"a.txt"}]}}"#,
        ]
        .join("\n");
        let said = read(&lines, 2);
        let texts: Vec<&str> = said.messages.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(texts, ["on it", "second"]);
        assert_eq!(said.doing.as_deref(), Some("Bash: List"));
        let done = format!(
            "{lines}\n{}",
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"done"}]}}"#
        );
        assert_eq!(read(&done, 1).doing, None);
        assert!(end_of(&"a".repeat(LONGEST + 5)).starts_with("[5 characters"));
    }
}
