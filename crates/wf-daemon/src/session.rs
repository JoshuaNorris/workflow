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
//! child, reports its exit, and — in the same breath, because on unix that is
//! the only safe moment (see [`crate::contain`]) — ends whatever the child
//! started and is leaving behind.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::watch;

use wf_core::proto::EntityId;
use wf_core::screen::{Grid, Line};
use wf_screen::Screen;

use crate::contain::{self, Hold};

/// What to run, and where. Layer 4 builds one of these from a harness; the
/// shell builds one of itself. Nothing here knows which it was handed, and the
/// program is already an absolute path by the time it arrives — resolving it is
/// Layer 4's job, because on Windows it is the job.
#[derive(Clone, Debug)]
pub struct Spawn {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Added to the inherited environment.
    pub env: Vec<(String, String)>,
}

/// What a session reports about itself, typed — never "here is the screen, go
/// and look at it". The two Layer 4 asked for, and no more.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionEvent {
    /// The child has gone, with its exit code if it had one.
    Exited(Option<i32>),
    /// The child said whether it is busy (OSC 9;4). The only word anyone gets
    /// when a turn is cancelled.
    Progress(bool),
}

pub struct Session {
    pub id: EntityId,
    screen: Mutex<Screen>,
    /// `None` once the session has been let go: the child is long gone, and
    /// the terminal behind it was the expensive part.
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    /// `None` for the same reason, and with it go two kernel handles: the
    /// child's, and on Windows the job's.
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    /// The child and everything it starts (L1 D6). Dropping it ends them.
    /// Shared rather than borrowed under the lock, because waiting for a tree
    /// to die must not hold a lock the thread doing the killing needs.
    hold: Mutex<Option<Arc<Hold>>>,
    /// Set when we are the reason it is ending. What makes the difference
    /// between "it exited" and "we stopped it" in what the row reports.
    stopped: AtomicBool,
    /// Bumped whenever the screen may have changed. Only the latest value
    /// matters, which is exactly what makes a burst of output one frame.
    changed: watch::Sender<u64>,
    /// `Some` once the child has gone; the inner value is its exit code.
    exit: Mutex<Option<Option<i32>>>,
    /// How many clients are being sent this screen. What "idle" means.
    watchers: AtomicUsize,
    /// When the last of them left. Where the idle clock starts.
    alone_since: Mutex<Instant>,
}

impl Session {
    /// Start `what` at `cols`×`rows`. `events` is called from whichever thread
    /// noticed — the reader for progress, the waiter for the exit, once the
    /// session has recorded it.
    pub fn spawn(
        id: EntityId,
        what: &Spawn,
        (cols, rows): (u16, u16),
        events: impl Fn(SessionEvent) + Send + Sync + 'static,
    ) -> io::Result<Arc<Session>> {
        let pair = native_pty_system()
            .openpty(size(cols, rows))
            .map_err(io::Error::other)?;

        let mut cmd = CommandBuilder::new(&what.program);
        cmd.args(&what.args);
        cmd.cwd(&what.cwd);
        // What the emulator actually is. Meaningless to a Windows console
        // program, and exactly what a unix one reads to choose its escapes.
        cmd.env("TERM", "xterm-256color");
        for (name, value) in &what.env {
            cmd.env(name, value);
        }

        let mut child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        // **Immediately**, before the child has had time to start anything of
        // its own: from here on its descendants are ours to end as well.
        let hold = Hold::around(child.as_ref());
        // The child holds its own handle now. Keeping ours would stop the
        // reader ever seeing the end of the output.
        drop(pair.slave);

        let reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;
        let session = Arc::new(Session {
            id,
            screen: Mutex::new(Screen::new(cols, rows)),
            writer: Mutex::new(Some(writer)),
            master: Mutex::new(Some(pair.master)),
            watchers: AtomicUsize::new(0),
            alone_since: Mutex::new(Instant::now()),
            killer: Mutex::new(Some(child.clone_killer())),
            hold: Mutex::new(Some(Arc::new(hold))),
            stopped: AtomicBool::new(false),
            changed: watch::Sender::new(0),
            exit: Mutex::new(None),
        });

        let events = Arc::new(events);
        let weak = Arc::downgrade(&session);
        let reading = Arc::clone(&events);
        std::thread::spawn(move || read_output(reader, weak, reading));
        let weak = Arc::downgrade(&session);
        std::thread::spawn(move || {
            let reported = child.wait().ok().map(|status| status.exit_code() as i32);
            let code = match weak.upgrade() {
                Some(session) => {
                    // **Here, and nowhere later.** The child has just been
                    // reaped by this thread, so on unix the group it names is
                    // still its own; a sweep from anywhere else could be
                    // signalling a stranger who inherited the number. What
                    // goes with it is everything the child started and left
                    // running, which a polite exit does not take with it.
                    session.sweep();
                    // What the platform says a killed process exited with is
                    // an artefact of how it was killed — 137 from a job we
                    // terminated, 1 from a signal — and reporting it invites
                    // the reader to look for meaning that is not there. A
                    // session we ended has no exit code.
                    let code = if session.stopped.load(Ordering::SeqCst) {
                        None
                    } else {
                        reported
                    };
                    *session.exit.lock().expect("exit lock") = Some(code);
                    session.bump();
                    code
                }
                None => reported,
            };
            events(SessionEvent::Exited(code));
        });
        Ok(session)
    }

    /// Bytes for the child. A failed write means it is gone, and the waiter is
    /// already reporting that; there is nothing to add. Nor is there anything
    /// to add for a session that has been let go: the terminal is not there to
    /// write to and the child it belonged to left long ago.
    pub fn write(&self, bytes: &[u8]) {
        if let Some(writer) = self.writer.lock().expect("writer lock").as_mut() {
            let _ = writer.write_all(bytes).and_then(|()| writer.flush());
        }
    }

    /// Ask the child to end, and end it if it will not — it and everything it
    /// started (L1 D6).
    ///
    /// The escalation is the portable one, because there is no `SIGTERM` on
    /// Windows: the interrupt byte into the terminal, a moment to act on it,
    /// a hangup to the process group where there is one, the rest of the
    /// grace, then the axe. An agent gets that moment to write out what it was
    /// doing; a shell sitting at a prompt ignores all of it and is killed,
    /// which costs the grace and nothing else.
    ///
    /// Blocking, for up to the grace. Every caller is on a thread that may
    /// block, and a caller that did not wait would be back to killing outright.
    pub fn stop(&self) {
        let grace = contain::grace();
        if self.exit().is_none() {
            // Recorded before the first thing that could end it, and only
            // then: a session that had already exited on its own keeps the
            // code it exited with, whoever asks about it afterwards.
            self.stopped.store(true, Ordering::SeqCst);
            let soft = contain::soft(grace);
            self.write(&[0x03]);
            if !self.gone_within(soft) {
                if let Some(hold) = self.hold() {
                    hold.hangup();
                }
                if !self.gone_within(grace.saturating_sub(soft)) {
                    self.cut();
                }
            }
        }
        // **The child going is not the end of it.** An agent CLI fans out into
        // workers, shells and MCP servers, and a polite exit does not take
        // them with it — nor does an interrupt, which a backgrounded child is
        // entitled to ignore and does. That sweep belongs to the waiter thread,
        // which is the one place it is safe to make; what is left to do here is
        // wait for it to have finished, because whoever called this is quite
        // likely about to delete the directory those processes are sitting in.
        self.gone_within(grace);
        if let Some(hold) = self.hold() {
            hold.settled(grace);
        }
    }

    /// End the direct child, with nothing asked first.
    ///
    /// The one process we are certain of, which matters most in the case where
    /// we could take no hold at all: the log said so at spawn, and this is
    /// still better than nothing. What the child started goes when the waiter
    /// reaps it.
    fn cut(&self) {
        if let Some(killer) = self.killer.lock().expect("killer lock").as_mut() {
            let _ = killer.kill();
        }
    }

    /// End everything in the hold. The waiter calls this as it reaps, and
    /// `Drop` calls it for a child that is still running.
    fn sweep(&self) {
        if let Some(hold) = self.hold() {
            hold.force();
        }
    }

    /// The hold, without keeping the lock: waiting on a tree to die must not
    /// hold a lock that the thread doing the killing needs.
    fn hold(&self) -> Option<Arc<Hold>> {
        self.hold.lock().expect("hold lock").clone()
    }

    /// Whether the child has gone within `how_long`. Polled rather than
    /// waited on: the waiter thread owns the child, and what it records is the
    /// one answer both of us trust.
    fn gone_within(&self, how_long: Duration) -> bool {
        let until = Instant::now() + how_long;
        while Instant::now() < until {
            if self.exit().is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.exit().is_some()
    }

    /// Text for the child, as a paste.
    ///
    /// Bracketed only when the child has asked for that (mode 2004), which is
    /// what a terminal does: an agent TUI asks and gets its markers; a plain
    /// `sh` never asks, and given them anyway takes `ESC [ 2 0 0 ~` as the
    /// first word of the command — "not found", and the `exit` behind it never
    /// happens. Found by the first CI run on Linux.
    ///
    /// A paste rather than typing, and **without** the Enter: every agent TUI
    /// gets confused by a paste that ends in a carriage return, which it reads
    /// as submit-mid-paste. Whoever sends the Enter sends it afterwards, as a
    /// write of its own (L4 D7).
    pub fn paste(&self, text: &str) {
        let marked = self.screen.lock().expect("screen lock").bracketed_paste();
        if !marked {
            self.write(text.as_bytes());
            return;
        }
        let mut bytes = Vec::with_capacity(text.len() + 12);
        bytes.extend_from_slice(b"[200~");
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"[201~");
        self.write(&bytes);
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
        if let Some(master) = self.master.lock().expect("master lock").as_ref() {
            let _ = master.resize(size(cols, rows));
        }
        screen.resize(cols, rows);
        drop(screen);
        self.bump();
    }

    /// Whether anyone is being sent this session's screen.
    pub fn watched(&self) -> bool {
        self.watchers.load(Ordering::SeqCst) > 0
    }

    /// How long since the last client stopped watching — or since it started,
    /// if nobody ever has.
    pub fn alone_for(&self) -> Duration {
        self.alone_since.lock().expect("alone since").elapsed()
    }

    /// Whether this session still holds a terminal.
    pub fn holding(&self) -> bool {
        self.master.lock().expect("master lock").is_some()
    }

    /// Let go of everything a finished session is still holding: its screen,
    /// its scrollback, and the pseudoconsole behind them — which on Windows is
    /// a console host process of its own, not just memory.
    ///
    /// **The row stays**, and so does everything that makes it useful: what it
    /// exited with, and, for an agent, the conversation, so it can still be
    /// picked up again. What goes is what nobody can read any more anyway. A
    /// client attaching afterwards is not refused; it gets an empty screen and
    /// the border that says the session has exited, which is the honest
    /// picture of a session whose output nobody kept.
    pub fn let_go(&self) {
        *self.screen.lock().expect("screen lock") = Screen::new(2, 1);
        *self.writer.lock().expect("writer lock") = None;
        *self.master.lock().expect("master lock") = None;
        // The child's handle and, on Windows, the job's. Two kernel handles is
        // not much, but "memory is flat overnight" ought to mean that what is
        // held does not climb with the number of sessions that have ended.
        // Safe to drop: the waiter swept when it reaped, so the job is empty
        // and closing it kills nothing.
        *self.killer.lock().expect("killer lock") = None;
        *self.hold.lock().expect("hold lock") = None;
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
    /// straight back — the child may be blocked on one. Answers with whatever
    /// the child said about being busy, for the caller to pass on.
    fn output(&self, bytes: &[u8]) -> Option<bool> {
        let (replies, progress) = {
            let mut screen = self.screen.lock().expect("screen lock");
            screen.feed(bytes);
            (screen.take_replies(), screen.progress())
        };
        if !replies.is_empty() {
            self.write(&replies);
        }
        self.bump();
        progress
    }
}

/// Someone is watching a session's screen, for as long as this is held.
///
/// A guard rather than a pair of calls because the watching stops in three
/// ways — a detach, a client going away, and a task being cancelled — and only
/// one of them passes through anything that could remember to say so.
pub struct Watching(Arc<Session>);

impl Watching {
    pub fn on(session: Arc<Session>) -> Watching {
        session.watchers.fetch_add(1, Ordering::SeqCst);
        Watching(session)
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        if self.0.watchers.fetch_sub(1, Ordering::SeqCst) == 1 {
            *self.0.alone_since.lock().expect("alone since") = Instant::now();
        }
    }
}

impl Drop for Session {
    /// A session does not outlive the daemon: sessions survive the UI closing,
    /// not the daemon dying (overview, Josh's answer 2). Nor do its
    /// descendants — the hold going with it is what ends those.
    fn drop(&mut self) {
        // Only for a child that is still running. One that has gone was swept
        // by its waiter at the moment of reaping, and a second sweep from here
        // — which can be minutes later, because an attached client holds a
        // reference of its own — could reach a process group that is no longer
        // ours. The hold refuses it anyway; this is the reason it has to.
        if self.exit().is_some() {
            return;
        }
        self.stopped.store(true, Ordering::SeqCst);
        if let Ok(killer) = self.killer.get_mut() {
            if let Some(killer) = killer.as_mut() {
                let _ = killer.kill();
            }
        }
        if let Ok(hold) = self.hold.get_mut() {
            if let Some(hold) = hold.as_ref() {
                hold.force();
            }
        }
    }
}

fn read_output(
    mut reader: Box<dyn Read + Send>,
    session: Weak<Session>,
    events: Arc<impl Fn(SessionEvent)>,
) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                // Upgraded and dropped around the call, so a session being
                // dropped elsewhere is not held up by a burst of output.
                let progress = match session.upgrade() {
                    Some(session) => session.output(&buf[..n]),
                    None => None,
                };
                if let Some(busy) = progress {
                    events(SessionEvent::Progress(busy));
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
