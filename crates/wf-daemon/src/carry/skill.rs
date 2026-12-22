//! The send-file and send-secret skills, in every account on this machine.
//!
//! Written by `wf-daemon skill`, which `cargo rebuild` runs on each machine
//! once the new build is in place. It is kept in the program so that the two
//! cannot disagree about what the command is.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use wf_agent::accounts::Registry;
use wf_agent::conversations;

const SKILLS: [(&str, &str); 2] = [
    ("send-file", include_str!("skill.md")),
    ("send-secret", include_str!("secret.md")),
];
/// What says a skill by this name is ours to write over.
const OURS: &str = "Written by Workflow";

/// Put them in each account's folder. How many there are.
pub fn install() -> io::Result<usize> {
    let mut accounts: BTreeSet<PathBuf> = Registry::load()
        .iter()
        .flat_map(|r| r.accounts().iter().map(|a| a.config_dir.clone()))
        .collect();
    if accounts.is_empty() {
        accounts.extend(conversations::config_dir());
    }
    let exe = std::env::current_exe()?;
    let mut n = 0;
    for account in accounts.iter().filter(|dir| dir.is_dir()) {
        for (name, text) in SKILLS {
            write(account, name, text, &exe)?;
        }
        n += 1;
    }
    Ok(n)
}

fn write(account: &Path, name: &str, text: &str, exe: &Path) -> io::Result<()> {
    let dir = account.join("skills").join(name);
    let file = dir.join("SKILL.md");
    // Forward slashes: it is run from Bash.
    let exe = exe.display().to_string().replace('\\', "/");
    let text = text.replace("\r\n", "\n").replace("{exe}", &exe);
    match std::fs::read_to_string(&file) {
        Ok(old) if old == text => return Ok(()),
        Ok(old) if !old.contains(OURS) => {
            return Err(io::Error::other(format!(
                "{} is somebody else's skill of the same name, and was left alone",
                file.display()
            )))
        }
        _ => {}
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&file, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_names_the_program_and_leaves_another_skill_alone() {
        let account = std::env::temp_dir().join(format!("wf-skill-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&account);
        let write = |exe: &str| {
            SKILLS
                .iter()
                .try_for_each(|(name, text)| super::write(&account, name, text, Path::new(exe)))
        };
        write("/opt/wf-daemon").unwrap();
        let secret = std::fs::read_to_string(account.join("skills/send-secret/SKILL.md")).unwrap();
        assert!(secret.contains("\"/opt/wf-daemon\" secret get") && !secret.contains("{exe}"));
        let file = account.join("skills/send-file/SKILL.md");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("---\nname: send-file\n"));
        assert!(text.contains("\"/opt/wf-daemon\" send") && !text.contains("{exe}"));
        write("/elsewhere/wf-daemon").unwrap();
        std::fs::write(&file, "mine").unwrap();
        assert!(write("/opt/wf-daemon").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&account);
    }
}
