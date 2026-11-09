//! The agents a folder defines, for `claude --agent <name>`.
//!
//! The CLI reads them from `<folder>/.claude/agents/*.md`: a Markdown file
//! whose front matter carries the agent's `name` (what `--agent` takes) and a
//! `description`. That is all this reads, and only to check that an agent a
//! person asked for is one the folder has, and to say which ones it does have
//! when it is not.
//!
//! **What this relies on**, not a documented interface any more than the
//! transcripts are: the directory, and the `name:` line. A file with no
//! `name:` is known by its file name, which is what the CLI falls back on too.
//! Agents kept in the account's own config directory rather than the folder
//! are not offered: an agent project is a folder seen through one of *its*
//! agents.

use std::path::Path;

/// One agent a folder defines.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Defined {
    /// What `--agent` takes.
    pub name: String,
}

/// Every agent `folder` defines, sorted by name. Nothing there is an empty
/// list, which is the ordinary case.
pub fn in_folder(folder: &Path) -> Vec<Defined> {
    let mut found: Vec<Defined> = std::fs::read_dir(folder.join(".claude").join("agents"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("md") {
                return None;
            }
            let stem = path.file_stem()?.to_str()?.to_string();
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            Some(Defined {
                name: name_in(&text).unwrap_or(stem),
            })
        })
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.dedup_by(|a, b| a.name == b.name);
    found
}

/// The `name:` in a file's front matter, if it has front matter and a name in
/// it.
fn name_in(text: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    lines
        .take_while(|line| line.trim() != "---")
        .find_map(|line| line.strip_prefix("name:"))
        .map(|name| name.trim().trim_matches(['"', '\'']).to_string())
        .filter(|name| !name.is_empty())
}

/// What to call an agent's project: its name, a word at a time with a capital
/// — `doris-titan` is "Doris Titan".
pub fn title_of(agent: &str) -> String {
    agent
        .split(['-', '_', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_comes_from_the_front_matter() {
        let text = "---\nname: hanz\ndescription: health\ntools: Read\n---\n\nYou are Hanz.";
        assert_eq!(name_in(text).as_deref(), Some("hanz"));
        assert_eq!(
            name_in("---\nname: \"doris\"\n---\n").as_deref(),
            Some("doris")
        );
    }

    #[test]
    fn a_file_without_front_matter_has_no_name_of_its_own() {
        assert_eq!(name_in("You are Hanz.\nname: not this"), None);
        assert_eq!(name_in("---\ndescription: x\n---\nname: not this"), None);
    }

    #[test]
    fn a_folder_lists_what_it_defines() {
        let dir = std::env::temp_dir().join(format!("workflow-agents-{}", std::process::id()));
        let agents = dir.join(".claude").join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(agents.join("hanz.md"), "---\nname: hanz\n---\n").unwrap();
        std::fs::write(agents.join("plain.md"), "no front matter").unwrap();
        std::fs::write(agents.join("notes.txt"), "---\nname: nope\n---\n").unwrap();
        let names: Vec<String> = in_folder(&dir).into_iter().map(|d| d.name).collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, ["hanz", "plain"]);
        assert!(in_folder(Path::new("no-such-folder-anywhere-here")).is_empty());
    }

    #[test]
    fn a_project_is_called_after_its_agent() {
        assert_eq!(title_of("hanz"), "Hanz");
        assert_eq!(title_of("doris-titan"), "Doris Titan");
    }
}
