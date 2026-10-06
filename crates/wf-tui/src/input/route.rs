//! Stage 2: one ordered chain, evaluated top-down (D5).
//!
//! ```text
//! 1. hardwired unlock          Alt+Left — never rebindable, closes anything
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

use crate::input::{Action, Key, KeyChord, Mods};
use crate::model::Model;
use crate::msg::Effect;
use crate::overlay::OverlayOutcome;

/// The hardwired way back to the tree. Never rebindable.
///
/// This matters more than it sounds now that `Ctrl+C` is not an exit either: in
/// raw mode it is an ordinary key event, not a signal, so without exactly one
/// key that always returns you to the tree, a locked pane traps the keyboard
/// with no way out, and a user finds that on day one.
///
/// **Alt+Left, the "back" of a browser, paired with Right to go in.** It is the
/// *only* one, and it was removed-down-to on Josh's say-so (2026-10-05) before
/// it had been tried in his terminal — his words were "remove it anyway", after
/// being told what that risks. Ctrl+Q went first and Ctrl+Space before it (the
/// input layer never delivers the NUL byte it sends). Alt+Left is a real escape
/// sequence (`ESC [ 1 ; 3 D`), so it can get through; two things could still
/// stop it: a terminal may bind it itself (Windows Terminal moves pane focus on
/// it), and Claude may use it to move a word in its input box — here it is
/// ours first, so the second only costs that shortcut. **If it does not arrive,
/// there is no key out of a locked pane but closing the window.**
pub const HATCH: KeyChord = KeyChord {
    key: Key::Left,
    mods: Mods::ALT,
};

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
    if chord == HATCH {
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
    // Alt+Left is how to mean this app instead.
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

    // A project is held: the arrows, Enter and Esc are about it, and nothing
    // else gets through. A fold or a quit fired while carrying something is
    // the surprise a mode is there to prevent. Redraw is the one exception,
    // for the same reason it is an exception above.
    if m.reordering.is_some() {
        let plain = chord.mods.is_none();
        return match chord.key {
            Key::Up if plain => Route::Action(Action::ReorderUp),
            Key::Down if plain => Route::Action(Action::ReorderDown),
            Key::Enter | Key::Char('m') if plain => Route::Action(Action::ReorderPlace),
            Key::Esc if plain => Route::Action(Action::ReorderCancel),
            _ if m.keymap.lookup(chord) == Some(Action::Redraw) => Route::Action(Action::Redraw),
            _ => Route::Unhandled(chord),
        };
    }

    match m.keymap.lookup(chord) {
        Some(action) => Route::Action(action),
        None => Route::Unhandled(chord),
    }
}
