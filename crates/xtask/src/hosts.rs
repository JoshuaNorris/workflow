//! The other machines in `hosts.json`, brought up to date with the laptop.
//!
//! A host's daemon only talks to an app built from the same wire, so a
//! `cargo rebuild` that changes the wire leaves every host "out of date" until
//! someone logs in and rebuilds it. So the rebuild does that too: on each host
//! it pulls `main` into the checkout, builds, installs, and restarts the
//! daemon — **only when the daemon running there cannot talk to the new
//! build.** A restart ends every session the host runs, and a build that did
//! not touch the wire has no reason to.
//!
//! The host builds what GitHub has, not what is on this laptop, so commits not
//! pushed yet are named in a warning rather than silently missed.

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// What runs on each host. `same-wire` is asked by the binary just installed,
/// of the daemon still running from the old one.
const UPDATE: &str = r#"set -e
cd ~/Workflow
git fetch -q
git merge -q --ff-only origin/main
cargo build -q --release -j 2 -p wf-daemon -p wf-tui
install target/release/wf-daemon target/release/wf-tui ~/.local/bin/
if ~/.local/bin/wf-daemon same-wire; then
  echo "up to date at $(git log --oneline -1), sessions kept"
else
  systemctl --user restart wf-daemon
  echo "restarted on $(git log --oneline -1); its sessions ended"
fi"#;

/// One host being updated.
pub struct Update {
    name: String,
    child: Child,
}

/// Starts updating every host, all at once and alongside the local build.
pub fn start() -> Vec<Update> {
    let hosts = names();
    if !hosts.is_empty() {
        unpushed();
    }
    hosts
        .into_iter()
        .filter_map(|(name, ssh)| {
            let child = Command::new("ssh")
                .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
                .arg(&ssh)
                .arg(UPDATE)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            match child {
                Ok(child) => Some(Update { name, child }),
                Err(e) => {
                    eprintln!("{name}: could not run ssh: {e}");
                    None
                }
            }
        })
        .collect()
}

/// Waits for each host and says how it went. A host that failed is reported
/// and left as it was; it never stops the app starting.
pub fn finish(updates: Vec<Update>) {
    for Update { name, child } in updates {
        // A host's build takes a minute or more; say what the wait is for.
        println!("{name}: waiting for its build...");
        match child.wait_with_output() {
            Ok(out) if out.status.success() => {
                print!("{name}: {}", String::from_utf8_lossy(&out.stdout));
            }
            Ok(out) => {
                let err = String::from_utf8_lossy(&out.stderr);
                eprintln!("{name}: not updated, left as it was\n{}", err.trim_end());
            }
            Err(e) => eprintln!("{name}: not updated: {e}"),
        }
    }
}

/// `(name, ssh)` for each host in `hosts.json`; none if there is no file.
fn names() -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(file()) else {
        return Vec::new();
    };
    let Ok(serde_json::Value::Array(hosts)) = serde_json::from_str(&text) else {
        eprintln!("{}: not a list of hosts; none updated", file().display());
        return Vec::new();
    };
    hosts
        .iter()
        .filter_map(|h| {
            let name = h.get("name")?.as_str()?.to_string();
            let ssh = h.get("ssh")?.as_str()?.to_string();
            // ssh would read a leading `-` as an option.
            (!ssh.is_empty() && !ssh.starts_with('-')).then_some((name, ssh))
        })
        .collect()
}

fn file() -> PathBuf {
    wf_core::dirs::data_dir().join("hosts.json")
}

/// Warns when this checkout has commits GitHub does not, since that is what
/// the hosts build.
fn unpushed() {
    let out = Command::new("git")
        .args(["rev-list", "--count", "@{upstream}..HEAD"])
        .output();
    let count = out
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(0);
    if count > 0 {
        eprintln!(
            "warning: {count} commit(s) here are not pushed; the other machines build what \
             GitHub has, without them"
        );
    }
}
