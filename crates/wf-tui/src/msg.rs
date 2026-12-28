//! What comes in, and what goes out.
//!
//! `Msg` is everything that can wake the app: a key, the mouse, a paste, word
//! from the daemon or about the connection to it. `Effect` is everything the
//! app asks the outside world for. Keeping both as plain data is what makes the loop
//! swappable — the tests push `Msg`s straight in and read `Effect`s straight
//! out, with no terminal, no socket and no runtime in the way.

use wf_core::proto::{Event, Request};

use crate::hosts::HostNo;
use crate::input::{KeyChord, Mouse};

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Msg {
    Key(KeyChord),
    /// The wheel or a click. Where it lands decides what it means.
    Mouse(Mouse),
    /// Text the terminal marked as pasted (X4). One message, however many
    /// lines.
    Paste(String),
    /// The terminal changed size. Carries no size: the next frame measures it,
    /// which is the only measurement Rule 1 trusts.
    Resize,
    /// The connection to the daemon came up or went down.
    Link(LinkEvent),
    /// Something the daemon said: the tree, a change to it, a screen frame.
    Daemon(Event),
    /// The same two, from a daemon on another machine (M3.21): its link came
    /// up or went down, or it said something — with every id in it already
    /// carrying the host's number, so the rest of the app can key it like any
    /// other.
    HostLink(HostNo, LinkEvent),
    HostDaemon(HostNo, Event),
    /// Something other than the app changed which projects are copies of one
    /// (M3.31): the file, as it is now.
    Links(crate::model::world::Links),
    /// A panic somewhere in the app, already reported and already off the
    /// screen (T21). Carries nothing: what happened is in
    /// [`crate::crash`], and this is only how the loop is woken up to read
    /// it — otherwise a panic with nobody at the keyboard would leave the app
    /// parked and invisible rather than gone.
    FellOver,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LinkEvent {
    /// Connected, and the daemon accepted the handshake.
    Up,
    /// Not connected, and why, in words. Sent again on every failed retry.
    Down(String),
    /// Another machine's daemon answered but was built from different code.
    /// Says so in words, and is sent again on every retry until it is rebuilt.
    OutOfDate(String),
    /// Something a person chose was held for the link to come back, and it did
    /// not come back in time. Says which action, in words, and goes to the
    /// same panel as anything else that did not happen — a second surface for
    /// "that did not work" would be a second thing to learn.
    Failed(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Leave. A flag on the model would have worked; an effect means the one
    /// thing `update` currently asks for goes out the same door as everything
    /// that comes later, so the drain is exercised rather than merely declared.
    Quit,
    /// Bytes for the attached session's child: what was typed or pasted into
    /// it, already spelled for its modes. The loop addresses it to the pane's
    /// session.
    PaneWrite(Vec<u8>),
    /// Anything else for the daemon.
    Send(Request),
    /// Several requests, in order: the same mark set on every copy of a linked
    /// project (M3.27), from one key or one confirmation.
    SendAll(Vec<Request>),
    /// Start the next frame from nothing: the modes the app depends on written
    /// into the host terminal again, and the whole screen redrawn rather than
    /// diffed against what the renderer believes is up there.
    ///
    /// Asked for by the redraw key, and by a resize — the one moment the app
    /// already knows the host may have been through something. One effect for
    /// both, so there is one piece of code that knows what "from nothing"
    /// means, and [`Repaint`] for the one thing the two differ about.
    Repaint(Repaint),
    /// Stop the daemon, then leave. Its own effect rather than a `Send` and a
    /// `Quit`, because the request has to be *written* before the process goes
    /// — and nothing can know that a request handed to the link task ever
    /// reached the socket. The loop only records that it was asked; the binary
    /// says it for itself once the loop has returned.
    StopDaemon,
    /// A named command for the harness, chosen from the jump list. The id is
    /// the harness's own; Layer 3 never looks inside it. Nothing carries these
    /// out yet — Layer 4 is what they are for — so the loop drops them, and the
    /// seam is exercised by `tests/seam.rs` rather than merely declared.
    Harness(&'static str),
    /// Text for the clipboard: what was highlighted in the pane, the moment
    /// the button came up. The loop hands it to whatever the binary gave it to
    /// put things on the clipboard with, and drops it when it was given none.
    Copy(String),
    /// A web address to open in the browser of the machine the app is on. Like
    /// `Copy`, dropped when the loop was given nothing to do it with.
    OpenLink(String),
}

/// How hard a repaint tries.
///
/// The work is one piece of code either way; this is the one thing the two
/// callers disagree about, and it is about *the host's* tolerance rather than
/// about cost.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Repaint {
    /// The redraw key: somebody has said the screen is wrong, so everything
    /// the app switched on at startup goes out again, the alternate screen
    /// included.
    Everything,
    /// A resize. Only the modes a terminal is content to be told twice —
    /// paste, the mouse, the cursor. Entering the alternate screen is not one
    /// of them: a terminal may take a second request as a fresh
    /// save-and-clear, and a window drag is one of those per event.
    Routine,
}
