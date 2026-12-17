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
//!
//! **Two kinds of host** (M3.26). Each is asked first what it is, by sending
//! `echo $env:OS`: PowerShell says `Windows_NT`, cmd echoes it back as it is,
//! and a Unix shell expands `$env` to nothing and says `:OS`. A Unix host
//! gets the bash script below; a Windows host gets [`WINDOWS`], sent encoded
//! so no shell between here and PowerShell rewrites it. Both do the same
//! thing in their own words, and both restart the daemon only when the wire
//! changed. Each script names its host's own setup — the checkout path, the
//! service or scheduled task — because that is where each box was set up.

use std::io;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread::JoinHandle;

/// What runs on a Unix host. `same-wire` is asked by the binary just
/// installed, of the daemon still running from the old one.
const UPDATE: &str = r#"set -e
cd ~/Workflow
git fetch -q
git merge -q --ff-only origin/main
cargo build -q --release -j 2 -p wf-daemon -p wf-tui
install target/release/wf-daemon target/release/wf-tui ~/.local/bin/
~/.local/bin/wf-daemon skill >/dev/null || true
if ~/.local/bin/wf-daemon same-wire; then
  echo "up to date at $(git log --oneline -1), sessions kept"
else
  systemctl --user restart wf-daemon
  echo "restarted on $(git log --oneline -1); its sessions ended"
fi"#;

/// What runs on a Windows host, in PowerShell 5.1.
///
/// Windows will not overwrite a program that is running, and the installed
/// daemon is running, but it will rename one: the old binary is moved aside
/// under a dated name and the new one copied in, and the running daemon goes
/// on from the renamed file. The moved-aside copies are deleted at the start
/// of the next update, each one that is no longer running. Every relay the
/// app opens after that starts from the new binary.
///
/// A restart is the scheduled task stopped and started, with any daemon it
/// left behind ended by hand first — but never a relay, which is the app's
/// connection and ends by itself when its daemon goes. Progress records are
/// turned off because, with stderr not a console, PowerShell writes them there
/// as XML around the one line that says what went wrong.
const WINDOWS: &str = r#"$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
function Fail($what) { [Console]::Error.WriteLine("$what"); exit 1 }
trap { Fail $_ }
Set-Location (Join-Path $HOME 'code\workflow') -ErrorAction Stop
git fetch -q
if ($LASTEXITCODE) { Fail 'git fetch failed' }
git merge -q --ff-only origin/main
if ($LASTEXITCODE) { Fail 'main could not be fast-forwarded here' }
& (Join-Path $HOME '.cargo\bin\cargo.exe') build -q --release -j 2 -p wf-daemon
if ($LASTEXITCODE) { Fail 'the build failed' }
$head = git log --oneline -1
$new = Join-Path (Get-Location) 'target\release\wf-daemon.exe'
$bin = Join-Path $HOME '.local\bin'
$exe = Join-Path $bin 'wf-daemon.exe'
& $new same-wire
$same = $LASTEXITCODE -eq 0
New-Item -ItemType Directory -Force $bin -ErrorAction Stop | Out-Null
Get-ChildItem $bin -Filter 'wf-daemon.old-*.exe' | ForEach-Object { Remove-Item $_.FullName -Force -ErrorAction SilentlyContinue }
if (Test-Path $exe) { Rename-Item $exe ('wf-daemon.old-' + (Get-Date -Format 'yyyyMMddHHmmss') + '.exe') -ErrorAction Stop }
Copy-Item $new $exe -ErrorAction Stop
& $exe skill | Out-Null
if ($same) { "up to date at $head, sessions kept"; exit 0 }
Stop-ScheduledTask -TaskName 'Workflow daemon' -ErrorAction SilentlyContinue
Get-CimInstance Win32_Process -Filter "Name LIKE 'wf-daemon%'" |
  Where-Object { $_.CommandLine -notmatch '\srelay(\s|$)' } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
Start-ScheduledTask -TaskName 'Workflow daemon' -ErrorAction Stop
"restarted on $head; its sessions ended""#;

/// One host being updated, on a thread of its own: asking what it is, then
/// updating it, while the local build runs.
pub struct Update {
    name: String,
    job: JoinHandle<io::Result<Output>>,
}

/// Starts updating every host, all at once and alongside the local build.
pub fn start() -> Vec<Update> {
    let hosts = names();
    if !hosts.is_empty() {
        unpushed();
    }
    hosts
        .into_iter()
        .map(|(name, ssh)| Update {
            name,
            job: std::thread::spawn(move || update(&ssh)),
        })
        .collect()
}

/// ssh, told not to prompt and not to wait long for a machine that is not
/// there, with nothing on its stdin.
fn ssh(host: &str, command: &str) -> io::Result<Output> {
    Command::new("ssh")
        .args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"])
        .arg(host)
        .arg(command)
        .stdin(Stdio::null())
        .output()
}

fn update(host: &str) -> io::Result<Output> {
    let asked = ssh(host, "echo $env:OS")?;
    if !asked.status.success() {
        // Unreachable, or turned away: what ssh said is the reason.
        return Ok(asked);
    }
    let script = if is_windows(&String::from_utf8_lossy(&asked.stdout)) {
        powershell(WINDOWS)
    } else {
        UPDATE.to_string()
    };
    ssh(host, &script)
}

/// Whether `echo $env:OS` came back from Windows: PowerShell expands it, cmd
/// leaves it as it is, and a Unix shell says `:OS`.
fn is_windows(said: &str) -> bool {
    said.contains("Windows_NT") || said.contains("$env:OS")
}

/// A PowerShell script as one command line that no shell on the way can
/// rewrite: base64 of its UTF-16LE text, which is what `-EncodedCommand`
/// takes.
fn powershell(script: &str) -> String {
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    format!(
        "powershell -NoProfile -NonInteractive -OutputFormat Text -EncodedCommand {}",
        base64(&utf16)
    )
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Waits for each host and says how it went. A host that failed is reported
/// and left as it was; it never stops the app starting.
pub fn finish(updates: Vec<Update>) {
    for Update { name, job } in updates {
        // A host's build takes a minute or more; say what the wait is for.
        println!("{name}: waiting for its build...");
        match job.join() {
            Ok(Ok(out)) if out.status.success() => {
                print!("{name}: {}", String::from_utf8_lossy(&out.stdout));
            }
            Ok(Ok(out)) => {
                let err = String::from_utf8_lossy(&out.stderr);
                eprintln!("{name}: not updated, left as it was\n{}", err.trim_end());
            }
            Ok(Err(e)) => eprintln!("{name}: not updated: could not run ssh: {e}"),
            Err(_) => eprintln!("{name}: not updated: its update fell over"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_alphabet_and_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn a_powershell_script_is_sent_as_utf16_base64() {
        // "hi" in UTF-16LE is 68 00 69 00.
        assert!(powershell("hi").ends_with("-EncodedCommand aABpAA=="));
    }

    #[test]
    fn the_answer_to_echo_env_os_says_which_kind_of_host() {
        assert!(is_windows("Windows_NT\r\n"), "PowerShell");
        assert!(is_windows("$env:OS\r\n"), "cmd");
        assert!(!is_windows(":OS\n"), "a Unix shell");
    }
}
