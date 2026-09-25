//! Somewhere for a panic on any thread to be noticed, and to be stopped by
//! (T21).
//!
//! The hook M3.0 installed is process-wide and knows nothing about the loop. A
//! panic on a background thread runs the whole leaving sequence — off the
//! alternate screen, the cursor back, mouse reporting off — and then the loop,
//! which is still alive and still has a frame in hand, goes on drawing into the
//! shell the person is now looking at. This is the piece that was missing when
//! T14 went in: somewhere for the app to find out and stop.
//!
//! **Two steps rather than one**, because the app wants two different things at
//! two different moments:
//!
//! * the instant the terminal starts going back to the shell, nothing more may
//!   be drawn — [`falling`], called from inside the hook before it writes a
//!   byte;
//! * once the panic message has been printed, the app leaves — [`fell`], called
//!   from a hook chained *behind* the one that prints it.
//!
//! One step would have to pick which of the two races to lose. Stop the loop as
//! the terminal goes back and the process can exit with the panic message half
//! printed; wait until the message is out and a frame can still land on the
//! shell in between. Neither is acceptable when the whole complaint is "it
//! looks like it is working while writing over something else".
//!
//! **Globals, because the hook has nowhere else to write.** It is a plain `fn`
//! with nothing captured in it, which is exactly what lets T14 compare it by
//! identity, so a handle passed in is not on offer.
//!
//! **Only [`falling`] is held to the no-lock, no-allocation rule**, and it is
//! two atomic stores. It runs on whichever thread fell over, possibly while the
//! main thread is halfway through a frame, before anything has been printed:
//! blocking there would turn a crash into a hang with nothing on screen to say
//! why. [`fell`] is a different moment — the panic message is already out — and
//! it does allocate and can block briefly, in `thread::current`, in the
//! `OnceLock` behind [`who`], and in the send below. That is affordable because
//! the hook it is chained behind has just formatted and printed the whole panic
//! message, which does far more of both.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::thread::Thread;

use tokio::sync::mpsc::{Sender, WeakSender};

use crate::msg::Msg;

/// How the app is doing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Footing {
    /// Nothing has fallen over.
    Standing = 0,
    /// Something has, and is being reported: the terminal is on its way back to
    /// the shell and the panic message is on its way to stderr. Nothing may be
    /// drawn from here, but the app is not gone yet — leaving now would cut the
    /// message off mid-print.
    Falling = 1,
    /// Reported. The app leaves, with something other than success.
    Fell = 2,
}

static FOOTING: AtomicU8 = AtomicU8::new(Footing::Standing as u8);

/// Whether the hook put the terminal back for itself.
///
/// Separate from [`Footing`] because the two really are different facts, and
/// the app acts on both. termina's hook opens a fresh handle to the console
/// first and **skips the whole restoring body if it cannot**, so a panic can
/// reach [`fell`] with nothing undone at all. Whoever leaves has to know which
/// happened: writing the leaving sequence a second time, after termina has put
/// the console's *original* output mode back, prints thirty bytes of literal
/// escape codes into the person's prompt on any shell that had not already
/// enabled VT processing.
static HANDED_BACK: AtomicBool = AtomicBool::new(false);

/// The thread that fell over, so the app can say which one. Set once: a second
/// panic while the first is being reported says nothing new.
static WHO: OnceLock<Thread> = OnceLock::new();

/// Where to knock so the loop wakes up and reads [`footing`].
///
/// Weak on purpose. A live sender held here would keep the app's channel open
/// for the life of the process, and "every sender is gone" is how the loop
/// currently notices that the threads feeding it have died.
static DOORBELL: OnceLock<WeakSender<Msg>> = OnceLock::new();

/// How the app is doing. Cheap enough for the loop to ask every turn.
pub fn footing() -> Footing {
    match FOOTING.load(Ordering::Acquire) {
        0 => Footing::Standing,
        1 => Footing::Falling,
        _ => Footing::Fell,
    }
}

/// Something is falling over: no more frames.
///
/// Called from the panic hook itself, before it writes a byte at the terminal,
/// so the last frame the loop can possibly decide on is one taken while the app
/// still owned the screen.
///
/// It also records that the hook is the one putting the terminal back, which is
/// the question [`already_handed_back`] answers for whoever leaves.
///
/// `fetch_max` rather than a plain store because this and [`fell`] race on two
/// threads and the app only ever goes one way along [`Footing`] — a late
/// `Falling` must not undo a `Fell` that has already sent the app home.
pub fn falling() {
    HANDED_BACK.store(true, Ordering::Release);
    FOOTING.fetch_max(Footing::Falling as u8, Ordering::AcqRel);
}

/// Whether the terminal has already been handed back to the shell by the hook,
/// so nobody does it a second time. See [`HANDED_BACK`].
pub fn already_handed_back() -> bool {
    HANDED_BACK.load(Ordering::Acquire)
}

/// It has fallen over and the reason has been printed: the app may go.
///
/// Called from a hook chained behind the one that prints the panic message, so
/// by the time this runs there is nothing left to cut off. This is also where
/// the loop is *woken*, which is the difference between an app that is gone and
/// an app that is wedged: without a knock, a panic while nothing else was
/// happening would leave the loop parked, invisible and doing nothing, until
/// somebody pressed a key.
pub fn fell() {
    let _ = WHO.set(std::thread::current());
    FOOTING.fetch_max(Footing::Fell as u8, Ordering::AcqRel);
    if let Some(app) = DOORBELL.get().and_then(WeakSender::upgrade) {
        // The state above is the truth; this is only the knock at the door,
        // and a knock that does not land costs latency rather than the app.
        // There are exactly two ways it can fail and neither strands anybody:
        //
        // * **Closed** — the loop has already dropped the receiver, so it has
        //   already left and is on its way to reading the state for itself.
        // * **Full** — there are messages queued, which means the loop's
        //   `recv` is ready and it is either running or has a wake pending.
        //   It cannot be parked on an empty channel *and* full at once: a
        //   parked loop is one whose `recv` saw nothing and registered a
        //   waker, and the send that filled the channel woke it. Every turn
        //   round the loop re-reads [`footing`] before it does anything else,
        //   so it leaves on the next one either way.
        let _ = app.try_send(Msg::FellOver);
    }
}

/// The thread that fell over, for the line the app leaves behind.
pub fn who() -> Option<&'static Thread> {
    WHO.get()
}

/// Knock on this channel when something falls over — the one the loop is
/// already listening to, so a panic wakes it exactly the way a keypress does.
///
/// **Said once**, by whoever owns the loop; there is only one loop, and a
/// second call is ignored rather than replacing the first. A test binary
/// therefore gets one doorbell between all of its tests: the first channel to
/// be offered is the one every later panic knocks on, and once that channel is
/// gone the knock simply does not land — which is a case the loop survives, but
/// it means a second test cannot expect a doorbell of its own.
pub fn wake_with(app: &Sender<Msg>) {
    let _ = DOORBELL.set(app.downgrade());
}

/// Put the app back on its feet.
///
/// Only the tests need this — a real app gets one panic and then leaves — and
/// they need it because the state here is process-wide while a test binary runs
/// many tests in the one process.
///
/// **It does not clear [`who`] or the doorbell**, both of which are set once
/// and for the life of the process. Nothing in the app reads either more than
/// once, and a test that wants to assert on [`who`] has to be the only test in
/// its binary that makes anything fall over.
pub fn forget() {
    HANDED_BACK.store(false, Ordering::Release);
    FOOTING.store(Footing::Standing as u8, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_remembers_which_thread_fell_and_never_gets_back_up() {
        forget();
        let fallen = std::thread::Builder::new()
            .name("the link".into())
            .spawn(|| {
                fell();
                // A `falling` landing after a `fell`. The two run on whichever
                // thread panicked and there is no ordering between them, so a
                // plain store here would put an app that had been sent home
                // back to merely falling — and it would then sit there, drawing
                // nothing and never leaving, which is the wedge this ticket is
                // about.
                falling();
            })
            .expect("a thread to fall over");
        fallen.join().expect("it does not actually panic");

        assert_eq!(footing(), Footing::Fell);
        assert_eq!(
            who().and_then(Thread::name),
            Some("the link"),
            "the app has to be able to say which thread went"
        );
        forget();
    }
}
