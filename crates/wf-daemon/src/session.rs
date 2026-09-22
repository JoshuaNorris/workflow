//! One child under a PTY, with its screen beside it.
//!
//! The screen is fed here, as the bytes arrive, and its answers go straight back
//! into the PTY — so ConPTY's startup cursor query is answered whether or not a
//! client is attached (L1 D0, D3). A client never sees a byte of output; it is
//! sent the screen, by [`serve`](crate::serve), when [`Session::watch`] says
//! it changed.
//!
//! Two threads per session. The reader holds only a weak reference, so a
//! session can be dropped while its reader is blocked; once dropped, the reader
//! keeps draining until the PTY closes rather than stopping, because closing a
//! pseudoconsole can wait on output nobody is reading. The waiter owns the
//! child and reports its exit.

use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::watch;

use wf_core::proto::EntityId;
use wf_core::screen::{Grid, Line};
use wf_screen::Screen;

use crate::shell::Shell;

pub struct Session {
    pub id: EntityId,
    screen: Mutex<Screen>,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// Bumped whenever the screen may have changed. Only the latest value
    /// matters, which is exactly what makes a burst of output one frame.
    changed: watch::Sender<u64>,
    /// `Some` once the child has gone; the inner value is its exit code.
    exit: Mutex<Option<Option<i32>>>,
}

impl Session {
    /// Start `shell` in `cwd` at `cols`×`rows`. `on_exit` runs on the waiter
    /// thread once the child has exited and the session has recorded it.
    pub fn spawn(
        id: EntityId,
        shell: &Shell,
        cwd: &Path,
        (cols, rows): (u16, u16),
        on_exit: impl FnOnce(Option<i32>) + Send + 'static,
    ) -> io::Result<Arc<Session>> {
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(io::Error::other)?;

        let mut cmd = CommandBuilder::new(&shell.program);
        cmd.args(&shell.args);
        cmd.cwd(cwd);
        // What the emulator actually is. Meaningless to a Windows console
        // program, and exactly what a unix one reads to choose its escapes.
        cmd.env("TERM", "xterm-256color");

        let mut child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        // The child holds its own handle now. Keeping ours would stop the
        // reader ever seeing the end of the output.
        drop(pair.slave);

        let reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;
        let session = Arc::new(Session {
            id,
            screen: Mutex::new(Screen::new(cols, rows)),
            writer: Mutex::new(writer),
            master: Mutex::new(pair.master),
            killer: Mutex::new(child.clone_killer()),
            changed: watch::Sender::new(0),
            exit: Mutex::new(None),
        });

        let weak = Arc::downgrade(&session);
        std::thread::spawn(move || read_output(reader, weak));
        let weak = Arc::downgrade(&session);
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|status| status.exit_code() as i32);
            if let Some(session) = weak.upgrade() {
                *session.exit.lock().expect("exit lock") = Some(code);
                session.bump();
            }
            on_exit(code);
        });
        Ok(session)
    }

    /// Bytes for the child. A failed write means it is gone, and the waiter is
    /// already reporting that; there is nothing to add.
    pub fn write(&self, bytes: &[u8]) {
        let mut writer = self.writer.lock().expect("writer lock");
        let _ = writer.write_all(bytes).and_then(|()| writer.flush());
    }

    /// The PTY and the screen together, so the next frame is at the new size.
    pub fn resize(&self, cols: u16, rows: u16) {
        if cols < 2 || rows < 1 {
            return;
        }
        let mut screen = self.screen.lock().expect("screen lock");
        if screen.size() == (cols, rows) {
            return;
        }
        let _ = self
            .master
            .lock()
            .expect("master lock")
            .resize(size(cols, rows));
        screen.resize(cols, rows);
        drop(screen);
        self.bump();
    }

    pub fn grid(&self) -> Grid {
        self.screen.lock().expect("screen lock").grid()
    }

    /// Scrollback by line number, answered from the screen as it is now: the
    /// epoch it is numbered in, the number of the first line, and the lines.
    pub fn scrollback(&self, from: u64, count: usize) -> (u32, u64, Vec<Line>) {
        let screen = self.screen.lock().expect("screen lock");
        let (first, lines) = screen.scrollback(from, count);
        (screen.history().epoch, first, lines)
    }

    /// Changes whenever the screen may have.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub fn exit(&self) -> Option<Option<i32>> {
        *self.exit.lock().expect("exit lock")
    }

    fn bump(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Output from the child: into the screen, and the screen's answers
    /// straight back — the child may be blocked on one.
    fn output(&self, bytes: &[u8]) {
        let replies = {
            let mut screen = self.screen.lock().expect("screen lock");
            screen.feed(bytes);
            screen.take_replies()
        };
        if !replies.is_empty() {
            self.write(&replies);
        }
        self.bump();
    }
}

impl Drop for Session {
    /// A session does not outlive the daemon: sessions survive the UI closing,
    /// not the daemon dying (overview, Josh's answer 2).
    fn drop(&mut self) {
        if let Ok(killer) = self.killer.get_mut() {
            let _ = killer.kill();
        }
    }
}

fn read_output(mut reader: Box<dyn Read + Send>, session: Weak<Session>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if let Some(session) = session.upgrade() {
                    session.output(&buf[..n]);
                }
            }
        }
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
