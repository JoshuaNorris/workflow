//! The queue between "here are some bytes for the child" and the write that
//! blocks.
//!
//! portable-pty hands out a **blocking** writer, and a child that has stopped
//! reading its input makes a write to it block for as long as it likes. The
//! daemon's runtime is a single thread, so a write made on that thread stops
//! everything the daemon does: every other connection, every screen on its way
//! to a client, the accept loop, the reaper and the hook listener. Giving each
//! session a thread that owns its writer is what keeps a slow child a slow
//! child rather than a frozen daemon.
//!
//! **Two lanes, and the short one first.** Typing and pastes go in the text
//! lane, which is bounded and may be refused. The urgent lane is neither, and
//! carries the two things that must never end up behind a paste:
//!
//! * the emulator's answers to the child. A child blocked on the cursor query
//!   it asks at startup, with sixteen megabytes of paste queued ahead of the
//!   answer, is a hang on launch — and until it reads, nothing else moves
//!   either.
//! * the interrupt that starts a session ending. Ending must never wait on a
//!   queue that the child is refusing to drain.
//!
//! Both are a few bytes, both are looked at again between chunks of text
//! rather than after all of it, and neither is ever refused. A reply therefore
//! waits for one chunk of paste at worst, not for the paste.
//!
//! The writer is owned by the draining thread outright rather than shared
//! behind a lock. That is deliberate: the lock this replaces was taken by the
//! session's reader thread as well, which is the only thing that makes the
//! child consume its input, so a child that stopped reading could wedge the
//! runtime thread and the reader thread together. Nothing here is ever locked
//! across a write.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Condvar, Mutex};

use wf_core::codec;
use wf_core::proto::EntityId;

/// The most text that may be waiting for a child that has stopped reading.
///
/// One whole frame's worth, because that is the largest single paste a client
/// can send: the queue can always take one of those, and a second one only
/// once the first has been drained. Generous on purpose — this only fills at
/// all when the child is not reading — and finite on purpose, because a child
/// that has genuinely stopped must not let the daemon's memory climb with
/// every keystroke aimed at it.
const BACKLOG: usize = codec::MAX_FRAME;

/// How much goes into one `write_all`.
///
/// Small enough that the urgent lane is looked at again promptly, large enough
/// that a megabyte of paste is not a quarter of a million syscalls.
const CHUNK: usize = 4 * 1024;

/// Bytes on their way to a session's child.
///
/// Handing bytes over never blocks and never fails: the queue takes them, or
/// says so in the log and takes nothing. Dropped — or closed by
/// [`Session::let_go`](crate::session::Session::let_go) — the draining thread
/// stops and whatever was still waiting is discarded, which is the right
/// answer for a child that is no longer there to read it.
pub struct Writer {
    id: EntityId,
    queue: Arc<Queue>,
}

struct Queue {
    waiting: Mutex<Waiting>,
    /// Woken by every hand-off and by closing.
    ready: Condvar,
}

#[derive(Default)]
struct Waiting {
    /// Answers the child may be blocked on, and the interrupt that starts a
    /// session ending. Drained before the text lane and never refused.
    urgent: VecDeque<u8>,
    /// Typing and pastes, bounded by [`BACKLOG`].
    text: VecDeque<u8>,
    /// Whether the refusal has been said. Once per session, not once per
    /// keystroke: a child that stopped reading stops reading for good, and the
    /// log would otherwise be the whole of whatever was typed at it.
    refused: bool,
    closed: bool,
}

impl Writer {
    /// Take `writer` off the runtime for good: from here it is written only by
    /// the thread this starts.
    pub fn draining(id: EntityId, writer: Box<dyn Write + Send>) -> Writer {
        let queue = Arc::new(Queue {
            waiting: Mutex::new(Waiting::default()),
            ready: Condvar::new(),
        });
        let draining = Arc::clone(&queue);
        std::thread::spawn(move || drain(draining, writer));
        Writer { id, queue }
    }

    /// Typing and pastes, behind whatever is already waiting.
    ///
    /// **Refused whole when the backlog is full**, rather than making room by
    /// dropping what is already queued: a paste with its first half missing is
    /// not a shorter paste, it is a different command, and the oldest bytes
    /// are precisely the ones the rest of a paste only makes sense after. What
    /// a person sees when this happens is that what they type stops reaching a
    /// program which has stopped listening — nothing is mangled, and nothing
    /// arrives minutes later.
    pub fn text(&self, bytes: &[u8]) {
        let mut waiting = self.queue.waiting.lock().expect("write queue");
        if waiting.closed {
            return;
        }
        if waiting.take(bytes) {
            drop(waiting);
            self.queue.ready.notify_one();
            return;
        }
        let first = !waiting.refused;
        waiting.refused = true;
        drop(waiting);
        if first {
            crate::log(format_args!(
                "session {}: not reading its input, so what is typed at it is going nowhere",
                self.id.0
            ));
        }
    }

    /// The emulator's answers to the child, and the interrupt that ends a
    /// session. Ahead of the text lane, and never refused — see the module
    /// comment for why either would be a hang rather than a delay.
    pub fn urgent(&self, bytes: &[u8]) {
        let mut waiting = self.queue.waiting.lock().expect("write queue");
        if waiting.closed {
            return;
        }
        waiting.urgent.extend(bytes);
        drop(waiting);
        self.queue.ready.notify_one();
    }

    /// Stop writing and let the terminal go.
    ///
    /// Takes no lock the draining thread could be holding — it holds none
    /// across a write — so this returns at once however wedged the child is.
    /// The thread itself leaves when its write comes back, which for a child
    /// that never reads is when the pseudoconsole behind it closes.
    pub fn close(&self) {
        self.queue.close();
    }
}

impl Drop for Writer {
    /// A session dropped without being let go still has a thread waiting on
    /// its queue, and nothing left to write to.
    fn drop(&mut self) {
        self.close();
    }
}

impl Waiting {
    /// Queue `bytes` for the child, or refuse them for want of room. Whole or
    /// not at all, for the reason on [`Writer::text`].
    fn take(&mut self, bytes: &[u8]) -> bool {
        if self.text.len() + bytes.len() > BACKLOG {
            return false;
        }
        self.text.extend(bytes);
        true
    }
}

impl Queue {
    fn close(&self) {
        self.waiting.lock().expect("write queue").closed = true;
        self.ready.notify_all();
    }
}

/// Write what is queued, urgent lane first, until there is nothing left to
/// write to.
///
/// A failed write means the child is gone. The waiter thread is already
/// reporting that and there is nothing here to add, so the queue is closed —
/// which stops anything else being handed over to a terminal that is not
/// there — and this thread ends.
fn drain(queue: Arc<Queue>, mut writer: Box<dyn Write + Send>) {
    loop {
        let chunk = {
            let mut waiting = queue.waiting.lock().expect("write queue");
            while !waiting.closed && waiting.urgent.is_empty() && waiting.text.is_empty() {
                waiting = queue.ready.wait(waiting).expect("write queue");
            }
            if waiting.closed {
                return;
            }
            let lane = if waiting.urgent.is_empty() {
                &mut waiting.text
            } else {
                &mut waiting.urgent
            };
            let take = lane.len().min(CHUNK);
            lane.drain(..take).collect::<Vec<u8>>()
        };
        if writer
            .write_all(&chunk)
            .and_then(|()| writer.flush())
            .is_err()
        {
            queue.close();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    /// A writer whose bytes land somewhere a test can read them, as slowly as
    /// the test asks — which is how a child that reads reluctantly is stood in
    /// for without a real one.
    struct Sink {
        written: Arc<Mutex<Vec<u8>>>,
        per_write: Duration,
    }

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.per_write);
            self.written.lock().expect("sink").extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Wait for `pred` to hold of what has been written, or give up.
    fn until(written: &Arc<Mutex<Vec<u8>>>, pred: impl Fn(&[u8]) -> bool) -> Vec<u8> {
        for _ in 0..5_000 {
            let now = written.lock().expect("sink").clone();
            if pred(&now) {
                return now;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("never written");
    }

    fn writer(per_write: Duration) -> (Writer, Arc<Mutex<Vec<u8>>>) {
        let written = Arc::new(Mutex::new(Vec::new()));
        let sink = Sink {
            written: Arc::clone(&written),
            per_write,
        };
        (Writer::draining(EntityId(1), Box::new(sink)), written)
    }

    #[test]
    fn what_is_handed_over_is_written_in_order() {
        let (writer, written) = writer(Duration::ZERO);
        writer.text(b"first ");
        writer.text(b"second");
        assert_eq!(until(&written, |w| w.len() >= 12), b"first second");
    }

    #[test]
    fn text_past_the_backlog_is_refused_whole_rather_than_cut() {
        let mut waiting = Waiting::default();
        assert!(waiting.take(&vec![b'.'; BACKLOG - 4]));
        assert!(!waiting.take(b"typed at a child that stopped reading"));
        assert_eq!(
            waiting.text.len(),
            BACKLOG - 4,
            "and not a byte of the refused one landed"
        );
        assert!(waiting.take(b"fits"), "what still fits still goes");
    }

    #[test]
    fn an_answer_the_child_is_waiting_for_goes_ahead_of_a_paste() {
        // Slow enough per chunk that the paste is many milliseconds of
        // writing, so the answer is handed over while it is still going.
        let (writer, written) = writer(Duration::from_millis(1));
        writer.text(&vec![b'.'; CHUNK * 32]);
        writer.urgent(b"\x1b[1;1R");
        let out = until(&written, |w| w.contains(&0x1b));
        assert!(
            out.len() < CHUNK * 8,
            "the answer waited for a chunk of the paste, not for the paste: {} bytes",
            out.len()
        );
    }

    #[test]
    fn a_closed_writer_takes_nothing_more() {
        let (writer, written) = writer(Duration::ZERO);
        writer.close();
        writer.text(b"too late");
        std::thread::sleep(Duration::from_millis(20));
        assert!(written.lock().expect("sink").is_empty());
    }
}
