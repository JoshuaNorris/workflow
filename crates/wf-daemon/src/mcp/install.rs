//! Telling each Claude account on this machine that the tools are here.
//!
//! In the account's own config, under `mcpServers`, which is where the CLI
//! looks for servers every project may use: a session started outside the app
//! has them too. This writes into a file the CLI owns, as
//! [`wf_agent::trust`] does and through the same careful write, one entry with
//! our own name on it.
//!
//! **It runs from a copy of this program** under another name. A session keeps
//! its server running for as long as it is open, and Windows will not replace
//! a program that is running; and `cargo rebuild` ends every `wf-daemon` it
//! finds, which would take the tools from sessions it has no quarrel with.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use wf_agent::accounts::{self, Registry};
use wf_agent::trust;

/// What the CLI knows it as: its tools are `mcp__workflow__…`.
const NAME: &str = "workflow";
const PROGRAM: &str = if cfg!(windows) {
    "workflow-mcp.exe"
} else {
    "workflow-mcp"
};

/// Put the copy in place and tell every account. How many now have it.
pub fn install() -> io::Result<usize> {
    let dir = wf_core::dirs::data_dir().join("bin");
    let exe = put(&std::env::current_exe()?, &dir)?;
    let mut configs: Vec<PathBuf> = Registry::load()
        .iter()
        .flat_map(|r| r.accounts().iter().map(accounts::config_file_of))
        .collect();
    if configs.is_empty() {
        configs.extend(trust::config_file());
    }
    let backups = wf_core::dirs::instance_dir().join("backups");
    let mut n = 0;
    // A config that is not there is an account that has never been used here.
    for config in configs.iter().filter(|c| c.is_file()) {
        tell(config, &exe, &backups)?;
        n += 1;
    }
    Ok(n)
}

/// Copy the program there, unless that is what is there already.
fn put(program: &Path, dir: &Path) -> io::Result<PathBuf> {
    wf_core::dirs::private_dir(dir)?;
    let to = dir.join(PROGRAM);
    let new = std::fs::read(program)?;
    for old in std::fs::read_dir(dir)?.flatten() {
        // Moved aside by an earlier update; one still running stays.
        if old.file_name().to_string_lossy().starts_with("old-") {
            let _ = std::fs::remove_file(old.path());
        }
    }
    if std::fs::read(&to).is_ok_and(|old| old == new) {
        return Ok(to);
    }
    let beside = dir.join(format!("new-{}", std::process::id()));
    // A copy and not a write, for the permission to run it.
    std::fs::copy(program, &beside)?;
    if to.exists() {
        std::fs::rename(&to, dir.join(format!("old-{}", wf_agent::rand::uuid())))?;
    }
    std::fs::rename(&beside, &to)?;
    Ok(to)
}

fn tell(config: &Path, exe: &Path, backups: &Path) -> io::Result<()> {
    let entry = json!({"type": "stdio", "command": exe, "args": ["mcp"], "env": {}});
    trust::change(config, backups, |document| {
        let servers = document.entry("mcpServers").or_insert_with(|| json!({}));
        let servers = servers
            .as_object_mut()
            .ok_or_else(|| "`mcpServers` is not a JSON object".to_string())?;
        match servers.get(NAME) {
            Some(there) if *there == entry => return Ok(false),
            Some(there) if !is_ours(there) => {
                return Err(format!(
                    "it has another server called {NAME}, which was left alone"
                ))
            }
            _ => {}
        }
        servers.insert(NAME.to_string(), entry);
        Ok(true)
    })
    .map(drop)
}

fn is_ours(entry: &Value) -> bool {
    entry["command"]
        .as_str()
        .is_some_and(|command| command.replace('\\', "/").ends_with(PROGRAM))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_is_told_once_and_keeps_everything_else() {
        let dir = std::env::temp_dir().join(format!("wf-mcp-install-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = dir.join(".claude.json");
        let read = || -> Value {
            serde_json::from_str(&std::fs::read_to_string(&config).unwrap()).unwrap()
        };
        std::fs::write(&config, r#"{"n":1,"mcpServers":{"other":{"command":"x"}}}"#).unwrap();
        let exe = dir.join("bin").join(PROGRAM);
        tell(&config, &exe, &dir.join("backups")).unwrap();
        let after = read();
        assert_eq!(
            (&after["n"], &after["mcpServers"]["other"]["command"]),
            (&json!(1), &json!("x"))
        );
        assert_eq!(after["mcpServers"][NAME]["args"], json!(["mcp"]));
        // A second time there is nothing to write, so nothing is kept of it.
        tell(&config, &exe, &dir.join("backups")).unwrap();
        assert_eq!(std::fs::read_dir(dir.join("backups")).unwrap().count(), 1);
        let theirs = r#"{"mcpServers":{"workflow":{"command":"somebody-elses"}}}"#;
        std::fs::write(&config, theirs).unwrap();
        assert!(tell(&config, &exe, &dir.join("backups")).is_err());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), theirs);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_build_takes_the_place_of_the_old_one() {
        let dir = std::env::temp_dir().join(format!("wf-mcp-put-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = dir.join("built");
        for body in ["one", "two", "two"] {
            std::fs::write(&program, body).unwrap();
            let to = put(&program, &dir.join("bin")).unwrap();
            assert_eq!(std::fs::read_to_string(to).unwrap(), body);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
