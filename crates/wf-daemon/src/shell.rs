//! Which program a session runs.
//!
//! Chosen, not configured, exactly as the TUI's scaffold chose it at M3.3:
//! `WORKFLOW_SHELL`, else PowerShell 7 if it is on `PATH` and Windows
//! PowerShell if not; `$SHELL` on unix. Since M3.13 the daemon opens one at
//! startup only when `WORKFLOW_SHELL` is set; the rest is for the tests.

use std::path::Path;

use crate::session::Spawn;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub program: String,
    pub args: Vec<String>,
}

impl Shell {
    pub fn detect() -> Shell {
        let program = std::env::var("WORKFLOW_SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(default_program);
        Shell {
            program,
            args: Vec::new(),
        }
    }

    /// What to run, for a session in `cwd`.
    pub fn spawn(&self, cwd: &Path) -> Spawn {
        Spawn {
            program: self.program.clone().into(),
            args: self.args.clone(),
            cwd: cwd.to_path_buf(),
            env: Vec::new(),
            env_remove: Vec::new(),
        }
    }

    /// What the tree calls it: the program's file name, no extension.
    pub fn name(&self) -> String {
        let path = std::path::Path::new(&self.program);
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.program.clone())
    }
}

#[cfg(windows)]
fn default_program() -> String {
    if on_path("pwsh.exe") {
        "pwsh.exe".to_string()
    } else {
        "powershell.exe".to_string()
    }
}

#[cfg(not(windows))]
fn default_program() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string())
}

#[cfg(windows)]
fn on_path(exe: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(exe).is_file()))
}
