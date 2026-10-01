//! The unix half of starting one, which is the standard library's.
//!
//! Split out of `launch.rs` alongside the Windows half (Rule 3). There is
//! almost nothing here, and that is a finding rather than an omission: every
//! descriptor the standard library opens is close-on-exec already, so the
//! `exec` keeps the three named below and drops the rest without being asked.
//! **Nobody has watched that happen on Linux**, which is the same gap the
//! process group below has — this machine is Windows.

use std::fs::File;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

pub fn spawn(program: &Path, out: File) -> io::Result<u32> {
    use std::os::unix::process::CommandExt;
    let errors = out.try_clone()?;
    Command::new(program)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out))
        .stderr(Stdio::from(errors))
        // Its own process group, so the terminal's Ctrl+C and its hangup on
        // close reach the app and not the daemon.
        .process_group(0)
        .spawn()
        .map(|child| child.id())
}
