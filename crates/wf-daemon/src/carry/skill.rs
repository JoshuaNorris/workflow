//! The send-file skill, in every account on this machine.
//!
//! Written by `wf-daemon skill`, which `cargo rebuild` runs on each machine
//! once the new build is in place. It is kept in the program so that the two
//! cannot disagree about what the command is.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use wf_agent::accounts::Registry;
use wf_agent::conversations;

const NAME: &str = "send-file";
const TEXT: &str = include_str!("skill.md");
/// What says a skill by this name is ours to write over.
const OURS: &str = "Written by Workflow";

/// Put it in each account's folder. How many there are.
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
        write(account, &exe)?;
        n += 1;
    }
    Ok(n)
}

fn write(account: &Path, exe: &Path) -> io::Result<()> {
    let dir = account.join("skills").join(NAME);
    let file = dir.join("SKILL.md");
    // Forward slashes: it is run from Bash.
    let exe = exe.display().to_string().replace('\\', "/");
    let text = TEXT.replace("\r\n", "\n").replace("{exe}", &exe);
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
        write(&account, Path::new("/opt/wf-daemon")).unwrap();
        let file = account.join("skills/send-file/SKILL.md");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("---\nname: send-file\n"));
        assert!(text.contains("\"/opt/wf-daemon\" send") && !text.contains("{exe}"));
        write(&account, Path::new("/elsewhere/wf-daemon")).unwrap();
        std::fs::write(&file, "mine").unwrap();
        assert!(write(&account, Path::new("/opt/wf-daemon")).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "mine");
        let _ = std::fs::remove_dir_all(&account);
    }
}
