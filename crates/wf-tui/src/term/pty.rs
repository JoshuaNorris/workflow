//! A shell under a PTY, owned by this process.
//!
//! **Scaffolding**, like `term/local.rs`: Layer 1 owns the PTY in the host, and
//! the pane will reach a session through Layer 2 at M3.5. Until then this is how
//! there is something live to look at. It uses `portable-pty`, Layer 1's chosen
//! PTY (L1 D2), whose ConPTY sets `INHERIT_CURSOR` — so the child is frozen at
//! startup until its cursor-position query is answered. `LocalScreen` writes
//! that answer; the loop sends it back through [`PaneIo::write`]. Nothing here
//! answers anything itself.
//!
//! Two threads per shell, both of which end on their own: one reads output,
//! one waits for the exit. They hand finished messages to the loop over the
//! same channel the keyboard uses.

use std::io::{self, Read, Write};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::mpsc::Sender;

use crate::msg::Msg;

/// What the loop needs of a PTY: somewhere to send bytes, and a size to set.
/// A trait so the loop can be driven in tests with no process behind it.
pub trait PaneIo {
    fn write(&mut self, bytes: &[u8]);
    fn resize(&mut self, cols: u16, rows: u16);
}

/// The program the pane runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub program: String,
    pub args: Vec<String>,
}

impl Shell {
    /// `WORKFLOW_SHELL` if set; otherwise PowerShell 7 if it is installed and
    /// Windows PowerShell if not; on unix, `$SHELL`.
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

    /// What the pane's title calls it: the program's file name, no extension.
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

pub struct LocalPty {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

impl LocalPty {
    /// Start `shell` at `cols`×`rows`, in the current directory. Output arrives
    /// on `tx` as [`Msg::PaneOutput`], and the exit as [`Msg::PaneExited`].
    pub fn spawn(shell: &Shell, cols: u16, rows: u16, tx: Sender<Msg>) -> io::Result<LocalPty> {
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(io::Error::other)?;

        let mut cmd = CommandBuilder::new(&shell.program);
        cmd.args(&shell.args);
        if let Ok(dir) = std::env::current_dir() {
            cmd.cwd(dir);
        }
        // What the emulator actually is. Meaningless to a Windows console
        // program, and exactly what a unix one reads to choose its escapes.
        cmd.env("TERM", "xterm-256color");

        let mut child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        // The child holds its own handle now. Keeping ours would stop the reader
        // ever seeing the end of the output.
        drop(pair.slave);

        let reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;
        let killer = child.clone_killer();

        let out = tx.clone();
        std::thread::spawn(move || read_output(reader, out));
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|status| status.exit_code() as i32);
            let _ = tx.blocking_send(Msg::PaneExited(code));
        });

        Ok(LocalPty {
            master: pair.master,
            writer,
            killer,
        })
    }
}

/// Chunks as they arrive. The pacer, not this thread, decides how often they
/// become frames.
fn read_output(mut reader: Box<dyn Read + Send>, tx: Sender<Msg>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                // The loop is gone; so is anyone who wanted this output.
                if tx
                    .blocking_send(Msg::PaneOutput(buf[..n].to_vec()))
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

impl PaneIo for LocalPty {
    /// A failed write means the child is gone, and its exit is already on its
    /// way to the loop by the other thread; there is nothing to add.
    fn write(&mut self, bytes: &[u8]) {
        let _ = self
            .writer
            .write_all(bytes)
            .and_then(|()| self.writer.flush());
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        let _ = self.master.resize(size(cols, rows));
    }
}

impl Drop for LocalPty {
    /// The shell does not outlive the app. With a PTY we own, nothing else
    /// could ever reattach to it.
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(2),
        pixel_width: 0,
        pixel_height: 0,
    }
}
