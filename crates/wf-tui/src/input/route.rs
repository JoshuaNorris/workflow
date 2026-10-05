//! Stage 2: one ordered chain, evaluated top-down (D5).
//!
//! ```text
//! 1. hardwired unlock          Ctrl+Q — never rebindable, closes anything
//! 2. redraw, unless the pane   no overlay may eat the way out of a bad screen
//!    has the keyboard
//! 3. overlay stack top         Consumed | Close | Act | Pass
//! 4. attached pane, if LOCKED  the agent has the keyboard
//! 5. keymap lookup             -> Action
//! 6. unhandled                 recorded, never beeped
//! ```
//!
//! One function with early returns, because the bug this shape prevents is a key
//! consumed twice, and that bug only exists when the order lives in more than
//! one place.
//!
//! A paste does not come through here: it is text, not a chord, and it has
//! exactly one place to go (`update/pane.rs`).

use crate::input::{Action, Key, KeyChord};
use crate::model::Model;
use crate::msg::Effect;
use crate::overlay::OverlayOutcome;

/// The hardwired way back to the tree. Never rebindable, and deliberately a
/// plain control byte (0x11) that every emulator delivers, conhost included.
///
/// This matters more than it sounds now that `Ctrl+C` is not an exit either: in
/// raw mode it is an ordinary key event, not a signal, so without exactly one
/// key that always returns you to the tree, a locked pane traps the keyboard
/// with no way out, and a user finds that on day one.
pub const HATCH: KeyChord = KeyChord::ctrl(Key::Char('q'));

/// The second way, for the hand that is already on the space bar: Ctrl+Space.
/// The terminal sends it as a NUL byte, which every emulator delivers and which
/// no program the pane runs has a use for — unlike Shift+Enter, which most
/// terminals cannot tell from Enter and which Claude takes for a new line, and
/// Esc, which is how Claude is interrupted. Hardwired for the same reason as
/// [`HATCH`], and means exactly the same thing.
pub const HATCH_ALSO: KeyChord = KeyChord::ctrl(Key::Char(' '));

/// Either of the two keys that go back to the tree.
pub fn is_hatch(chord: KeyChord) -> bool {
    chord == HATCH || chord == HATCH_ALSO
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Route {
    /// The hatch: close everything, give the tree the keyboard back.
    Hatch,
    /// The top overlay took it.
    Overlay,
    /// The agent has the keyboard.
    Pane(KeyChord),
    Action(Action),
    /// Bound to nothing. Recorded so a hint can say so; never beeped.
    Unhandled(KeyChord),
}

/// What an overlay's answer means for the stack, and where the input goes next.
/// `None` is `Pass` — carry on down the chain.
///
/// One function, used by the key path and the paste path both, because the two
/// used to have their own copies of this and disagreed: a paste could close an
/// overlay but an `Act` from one went nowhere.
pub fn settle(m: &mut Model, outcome: OverlayOutcome) -> Option<Route> {
    match outcome {
        OverlayOutcome::Consumed => Some(Route::Overlay),
        OverlayOutcome::Close => {
            m.overlays.pop();
            Some(Route::Overlay)
        }
        // Finished *and* asked for something. Popping first is what makes the
        // action land on the app rather than on the overlay that asked for it.
        OverlayOutcome::Act(action) => {
            m.overlays.pop();
            Some(Route::Action(action))
        }
        OverlayOutcome::Pass => None,
    }
}

/// Takes `&mut Model` because stage 2 cannot be decided without asking: an
/// overlay only knows whether a key is its own by trying it, and a `Close`
/// outcome pops it there and then.
pub fn route(m: &mut Model, chord: KeyChord, fx: &mut Vec<Effect>) -> Route {
    if is_hatch(chord) {
        return Route::Hatch;
    }

    // The redraw key is not an overlay's to eat. Every overlay consumes what
    // it does not recognise, so without this the way out of a host terminal
    // somebody else has confused stops working the moment one is open —
    // starting with the help screen, which is where a person goes to find out
    // what that key is.
    //
    // The pane below is the deliberate exception and keeps it: while the child
    // has the keyboard, Ctrl+L is the child's own "clear and redraw", and
    // Ctrl+Q is how to mean this app instead.
    let redraw = !m.pane_locked && m.keymap.lookup(chord) == Some(Action::Redraw);

    if !redraw {
        if let Some(top) = m.overlays.last_mut() {
            let outcome = top.on_key(chord, fx);
            if let Some(route) = settle(m, outcome) {
                return route;
            }
        }
    }

    if m.pane_locked {
        return Route::Pane(chord);
    }

    match m.keymap.lookup(chord) {
        Some(action) => Route::Action(action),
        None => Route::Unhandled(chord),
    }
}
