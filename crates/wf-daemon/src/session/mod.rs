//! One child under a PTY, with its screen beside it.
//!
//! The screen is fed here, as the bytes arrive, and its answers go straight back
//! into the PTY — so ConPTY's startup cursor query is answered whether or not a
//! client is attached (L1 D0, D3). A client never sees a byte of output; it is
//! sent the screen, by [`serve`](crate::serve), when [`Session::watch`] says
//! it changed.
//!
//! Three threads per session. The reader holds only a weak reference, so a
//! session can be dropped while its reader is blocked; once dropped, the reader
//! keeps draining until the PTY closes rather than stopping, because closing a
//! pseudoconsole can wait on output nobody is reading. The waiter owns the
//! child, reports its exit, and — in the same breath, because on unix that is
//! the only safe moment (see [`crate::contain`]) — ends whatever the child
//! started and is leaving behind. The third is [`writing`]'s, and exists so
//! that no write to a child ever happens on the daemon's runtime thread.
//!
//! How a session ends, and what it gives back when it has, is [`ending`] —
//! a child module because the file was getting long and that is where the
//! reasoning changes.

use std::io::{self, Read};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use tokio::sync::watch;

use wf_core::proto::EntityId;
use wf_core::screen::{Grid, Line};
use wf_screen::Screen;

use crate::contain::Hold;

mod ending;
mod writing;

pub use ending::Watching;

use writing::Writer;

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
    /// Taken out of it: a variable the child must not inherit.
    pub env_remove: Vec<String>,
}

/// What a session reports about itself, typed — never "here is the screen, go
/// and look at it". The two Layer 4 asked for, and no more.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SessionEvent {
    /// The child has gone, with its exit code if it had one.
    Exited(Option<i32>),
    /// The child said whether it is busy (OSC 9;4). Meant as the only word
    /// anyone gets when a turn is cancelled — though no harness we have
    /// actually sends it, which is T11's answer and T18's problem.
    Progress(bool),
}

pub struct Session {
    pub id: EntityId,
    screen: Mutex<Screen>,
    /// Bytes on their way to the child, written by a thread of the session's
    /// own. **Never written to from the daemon's runtime thread**, which is
    /// the whole point of it: a child that has stopped reading its input would
    /// otherwise stop every connection, every screen and every timer the
    /// daemon has (T4). Closed, not emptied, once the session is let go.
    writer: Writer,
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
    /// When the child last said anything at all.
    ///
    /// Layer 4 has no other way to tell a cancelled turn from a working one
    /// (T18): no hook fires on Esc and the CLI sends no progress sequence, so
    /// the silence is the whole of the evidence. Read once a minute by the
    /// status tick rather than pushed, because a working agent redraws its
    /// spinner several times a second and waking Layer 4 for each of those
    /// would cost more than the fact is worth.
    spoke: Mutex<Instant>,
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
        for name in &what.env_remove {
            cmd.env_remove(name);
        }
        for (name, value) in &what.env {
            cmd.env(name, value);
        }

        // Made **before** the child is, so that nothing but the assign itself
        // sits between `CreateProcess` returning and the child being held
        // (T16). On Windows that is a job object and its kill-on-close limit —
        // two kernel calls that used to happen with a live child already
        // running and free to fork.
        let mut hold = Hold::ready();
        let mut child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
        // **Immediately**, before the child has had time to start anything of
        // its own: from here on its descendants are ours to end as well.
        hold.take(child.as_ref());
        // The child holds its own handle now. Keeping ours would stop the
        // reader ever seeing the end of the output.
        drop(pair.slave);

        let reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;
        let session = Arc::new(Session {
            id,
            screen: Mutex::new(Screen::new(cols, rows)),
            writer: Writer::draining(id, writer),
            master: Mutex::new(Some(pair.master)),
            watchers: AtomicUsize::new(0),
            alone_since: Mutex::new(Instant::now()),
            spoke: Mutex::new(Instant::now()),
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

    /// Bytes for the child: typed, pasted, or the Enter that follows a paste.
    ///
    /// **Handed over, not written.** It returns as soon as the queue has taken
    /// the bytes, because every caller of this is either the daemon's runtime
    /// thread or a task on it, and the write itself can block for as long as
    /// the child likes. What happens to them from there — the order they keep,
    /// and what a full queue does — is [`writing`].
    ///
    /// Nothing for a session that has been let go: the terminal is not there
    /// to write to and the child it belonged to left long ago.
    pub fn write(&self, bytes: &[u8]) {
        self.writer.text(bytes);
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

    /// How long the child has said nothing. Zero for one that just did.
    pub fn silent_for(&self) -> Duration {
        self.spoke.lock().expect("spoke lock").elapsed()
    }

    fn bump(&self) {
        self.changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    /// Output from the child: into the screen, and the screen's answers
    /// straight back — the child may be blocked on one. Answers with whatever
    /// the child said about being busy, for the caller to pass on.
    ///
    /// **Nothing once the session has been let go.** The reader keeps draining
    /// after that on purpose — closing a pseudoconsole can wait on output
    /// nobody is reading — but a chunk that arrives after the terminal was
    /// given back has nowhere to go: the screen it would fill is the blank one
    /// handed to whoever attaches next, and a session whose output nobody kept
    /// must not sprout half a line of it a moment later.
    ///
    /// **Asked under the screen's own lock, which is the whole of what makes
    /// it true.** Asked before taking the lock, the answer can go stale in
    /// the gap: this thread is entitled to be preempted there, and
    /// `Session::let_go` hands the terminal back and blanks the screen while
    /// it waits. Under the lock there are only two orderings and no third —
    /// the chunk lands in the screen that is about to be thrown away, or it
    /// is refused — and neither leaves a dead child's last line in the blank
    /// screen the next client attaches to.
    fn output(&self, bytes: &[u8]) -> Option<bool> {
        let (replies, progress) = {
            let mut screen = self.screen.lock().expect("screen lock");
            if !self.holding() {
                return None;
            }
            *self.spoke.lock().expect("spoke lock") = Instant::now();
            screen.feed(bytes);
            (screen.take_replies(), screen.progress())
        };
        if !replies.is_empty() {
            // Ahead of whatever text is queued, and never refused: the child
            // may be blocked on one of these — the cursor query ConPTY asks at
            // startup is exactly that — and an answer that waits for a paste
            // the same child is not reading is a hang rather than a delay.
            self.writer.urgent(&replies);
        }
        self.bump();
        progress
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
