//! Fetching each box's record of working time to this machine (M3.28).
//!
//! The first thing this machine's daemon does with the boxes on its own,
//! without the app: the hub the cross-machine plan settled on, in the smallest
//! shape that is any use. Once a minute it asks every box in the hosts file
//! for whatever its record has gained since the last ask, over the same ssh
//! the app uses, and keeps it in that box's copy ([`crate::diary::far`]).
//!
//! **It asks with a command, not over the app's connection**, `wf-daemon
//! record <since>` beside the box's relay. That reads the box's files and
//! touches nothing else, so it needs no change to what the app and a daemon
//! say to each other — the change that would make every box restart its
//! daemon, ending its sessions, before it could answer.
//!
//! A box that is down, asleep or not yet rebuilt with the command is simply
//! asked again next minute; its record waits there and nothing is lost. What
//! went wrong is logged once each time it changes, not every minute.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;

use crate::daemon::Daemon;
use crate::diary::far::{self, LIMIT};

/// How often each box is asked.
pub const EVERY: Duration = crate::timekeeping::MINUTE;

/// How long one ask may take, ssh's connecting included, before it is given
/// up on until the next.
const TAKES: Duration = Duration::from_secs(120);

/// A box, as the hosts file names it. Only what asking needs: the app reads
/// the same file for everything else, and checks it properly (`wf-tui`'s
/// `hosts` module); a box it refuses is one this skips too, by its name.
#[derive(Clone, PartialEq, Eq, Debug, Deserialize)]
pub struct Host {
    pub name: String,
    pub ssh: String,
    #[serde(default = "default_relay")]
    pub relay: String,
}

fn default_relay() -> String {
    "~/.local/bin/wf-daemon relay".to_string()
}

/// The boxes in the hosts file, or none when there is no file or it does not
/// read. Names that could not be a folder here are left out.
pub fn hosts(path: &Path) -> Vec<Host> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let hosts: Vec<Host> =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap_or_default();
    hosts
        .into_iter()
        .filter(|h| {
            !h.name.trim().is_empty()
                && !h.name.contains(['/', '\\', ':'])
                && !h.name.starts_with('.')
                && !h.ssh.trim().is_empty()
                && !h.ssh.starts_with('-')
        })
        .collect()
}

/// The ssh command that asks `host` for its record from `since`
/// (milliseconds): the relay's own program, told `record` instead. `None` for
/// a relay that is not `<program> relay`, which there is no telling how to
/// ask.
pub fn command(host: &Host, since: u64) -> Option<(String, Vec<String>)> {
    told(host, &format!("record {since}"))
}

/// The ssh command that runs the box's own `wf-daemon` with these words.
pub fn told(host: &Host, words: &str) -> Option<(String, Vec<String>)> {
    let program = host.relay.trim().strip_suffix(" relay")?.trim_end();
    if program.is_empty() {
        return None;
    }
    let args = [
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        "-o",
        "ServerAliveInterval=5",
        "-o",
        "ServerAliveCountMax=3",
    ]
    .into_iter()
    .map(String::from)
    .chain([host.ssh.clone(), format!("{program} {words}")])
    .collect();
    Some(("ssh".to_string(), args))
}

/// Keep fetching, for as long as the daemon runs.
pub async fn keep(daemon: Arc<Daemon>) {
    let file = wf_core::dirs::data_dir().join("hosts.json");
    let mut said: HashMap<String, String> = HashMap::new();
    let mut tick = tokio::time::interval(EVERY);
    loop {
        tick.tick().await;
        let mut moved = false;
        for host in hosts(&file) {
            let outcome = fetch(&daemon, &host).await;
            let words = match &outcome {
                Ok(new) => {
                    moved |= *new > 0;
                    String::new()
                }
                Err(why) => why.clone(),
            };
            if said.get(&host.name) != Some(&words) {
                if words.is_empty() {
                    crate::log(format_args!(
                        "{}: its record is being copied here",
                        host.name
                    ));
                } else {
                    crate::log(format_args!("{}: record not copied: {words}", host.name));
                }
                said.insert(host.name.clone(), words);
            }
        }
        if moved {
            daemon.boxes_moved();
        }
    }
}

/// Ask `host` for everything since the copy's newest, a page at a time, and
/// keep it. How many facts were new, or why nothing came.
async fn fetch(daemon: &Daemon, host: &Host) -> Result<usize, String> {
    let mut new = 0;
    loop {
        let Some(since) = daemon.boxes.since(&host.name) else {
            return Ok(new);
        };
        let (program, args) =
            command(host, since).ok_or_else(|| format!("no way to ask `{}`", host.relay))?;
        let text = run(&program, &args).await?;
        let (header, facts) = far::parse(&text).ok_or_else(|| {
            let first = text.lines().next().unwrap_or_default().trim();
            if first.is_empty() {
                "it said nothing; is it rebuilt with `wf-daemon record`?".to_string()
            } else {
                format!("it said {first:?}")
            }
        })?;
        let full = facts.len() >= LIMIT;
        new += daemon.boxes.take(&host.name, header, facts);
        if !full {
            return Ok(new);
        }
    }
}

/// Run the ask, and what it printed if it worked.
async fn run(program: &str, args: &[String]) -> Result<String, String> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // Its own hidden console: this daemon usually has none, and a console
    // program started from it would otherwise open a window every minute.
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(TAKES, cmd.output())
        .await
        .map_err(|_| "it did not answer in time".to_string())?
        .map_err(|e| format!("could not run {program}: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let last = said.lines().rev().find(|l| !l.trim().is_empty());
        return Err(last
            .unwrap_or("it failed and said nothing")
            .trim()
            .to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_asked_with_its_relay_s_own_program() {
        let hosts: Vec<Host> = serde_json::from_str(
            r#"[{ "name": "merger-box", "ssh": "merger-box", "forward": [3000] },
                { "name": "studio-box", "ssh": "studio-box", "ports": [8080],
                  "relay": "C:/Users/josh52/.local/bin/wf-daemon.exe relay" }]"#,
        )
        .unwrap();
        let (program, args) = command(&hosts[0], 5).unwrap();
        assert_eq!(program, "ssh");
        assert_eq!(
            &args[args.len() - 2..],
            ["merger-box", "~/.local/bin/wf-daemon record 5"]
        );
        assert!(
            !args.iter().any(|a| a == "-L"),
            "the app forwards ports, not this"
        );
        let (_, args) = command(&hosts[1], 0).unwrap();
        assert_eq!(
            args.last().unwrap(),
            "C:/Users/josh52/.local/bin/wf-daemon.exe record 0"
        );
        let odd = Host {
            relay: "socat - UNIX:/run/wf.sock".into(),
            ..hosts[0].clone()
        };
        assert!(command(&odd, 0).is_none());
    }

    #[test]
    fn no_file_or_a_bad_name_is_no_box() {
        let dir = std::env::temp_dir().join(format!("wf-boxes-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        assert!(hosts(&dir.join("nothing.json")).is_empty());
        let file = dir.join("hosts.json");
        std::fs::write(
            &file,
            r#"[{ "name": "../up", "ssh": "x" }, { "name": "ok", "ssh": "ok" }]"#,
        )
        .unwrap();
        let names: Vec<String> = hosts(&file).into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["ok"]);
    }
}
