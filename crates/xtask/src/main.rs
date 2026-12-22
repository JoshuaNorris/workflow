//! `cargo rebuild`: stop a daemon left running, build, start the app.
//!
//! This is its own crate because it must not be the thing being replaced. The
//! daemon outlives the TUI by design, and Windows will not let cargo overwrite
//! an exe that is running, so a plain `cargo build` after closing the TUI fails
//! with "failed to remove file ...\wf-daemon.exe (os error 5)". A binary that
//! is neither the daemon nor the TUI can stop them first.
//!
//! It also brings the machines in `hosts.json` up to date ([`hosts`]), so a
//! change to what the app and a daemon say to each other does not leave them
//! unreachable.

mod hosts;

use std::process::{exit, Command};

/// The programs a build replaces and a person may have left running.
const RUNNING: [&str; 2] = ["wf-daemon.exe", "wf-tui.exe"];

fn main() {
    let task = std::env::args().nth(1).unwrap_or_default();
    match task.as_str() {
        "rebuild" => {
            stop_running();
            let updates = hosts::start();
            // Only the app, never the whole workspace: that would rebuild this
            // running xtask.exe too, which Windows will not let cargo replace.
            let built = cargo(&["build", "-p", "wf-daemon", "-p", "wf-tui"]);
            hosts::finish(updates);
            if !built {
                exit(1);
            }
            skill();
            run(&["run", "-p", "wf-tui"]);
        }
        _ => {
            eprintln!(
                "usage: cargo rebuild   (stop a running daemon, build, update the hosts, start the app)"
            );
            exit(2);
        }
    }
}

/// Ends any copy left running, and with it the sessions the daemon holds.
/// Not finding one is the usual case, so the answer is ignored.
fn stop_running() {
    for image in RUNNING {
        let stopped = Command::new("taskkill")
            .args(["/F", "/IM", image])
            .output()
            .is_ok_and(|out| out.status.success());
        if stopped {
            println!("stopped {image}");
        }
    }
}

/// Puts the send-file and send-secret skills in this machine's accounts, from the daemon just
/// built; each host's update does the same there (M3.29). Going without it is
/// no reason not to start the app, so what went wrong is only said.
fn skill() {
    let built = std::env::current_exe().map(|exe| exe.with_file_name("wf-daemon.exe"));
    if let Err(err) = built.and_then(|daemon| Command::new(daemon).arg("skill").status()) {
        eprintln!("the skills were not installed: {err}");
    }
}

/// Runs cargo with these arguments, and ends this process if
/// it fails, so a broken build does not go on to start the old app.
fn run(args: &[&str]) {
    if !cargo(args) {
        exit(1);
    }
}

/// Runs cargo with these arguments and says whether it worked, for a step
/// that has to wait for the hosts before giving up.
fn cargo(args: &[&str]) -> bool {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    match Command::new(cargo).args(args).status() {
        Ok(status) => status.success(),
        Err(err) => {
            eprintln!("could not run cargo: {err}");
            false
        }
    }
}
