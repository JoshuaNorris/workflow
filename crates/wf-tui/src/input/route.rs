//! Stage 2: one ordered chain, evaluated top-down (D5).
//!
//! ```text
//! 1. hardwired unlock          Ctrl+Q — never rebindable, closes anything
//! 2. overlay stack top         Consumed | Close | Act | Pass
//! 3. attached pane, if LOCKED  the agent has the keyboard
//! 4. keymap lookup             -> Action
//! 5. unhandled                 recorded, never beeped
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

/// Takes `&mut Model` because stage 2 cannot be decided without asking: an
/// overlay only knows whether a key is its own by trying it, and a `Close`
/// outcome pops it there and then.
pub fn route(m: &mut Model, chord: KeyChord, fx: &mut Vec<Effect>) -> Route {
    if chord == HATCH {
        return Route::Hatch;
    }

    if let Some(top) = m.overlays.last_mut() {
        match top.on_key(chord, fx) {
            OverlayOutcome::Consumed => return Route::Overlay,
            OverlayOutcome::Close => {
                m.overlays.pop();
                return Route::Overlay;
            }
            // Finished *and* asked for something. Popping first is what makes
            // the action land on the app rather than on the overlay that
            // asked for it.
            OverlayOutcome::Act(action) => {
                m.overlays.pop();
                return Route::Action(action);
            }
            OverlayOutcome::Pass => {}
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
