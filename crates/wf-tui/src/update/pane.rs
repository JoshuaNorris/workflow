//! The pane: what its child said, what is typed into it, and who has the
//! keyboard.

use crate::input::KeyChord;
use crate::model::Model;
use crate::msg::Effect;
use crate::term::{encode_key, encode_paste};

pub fn output(m: &mut Model, bytes: &[u8], fx: &mut Vec<Effect>) {
    let Some(pane) = &mut m.pane else { return };
    pane.screen.feed(bytes);
    // Answered in the same turn as the question, because the child may be
    // blocked on it — ConPTY is, at startup, until its cursor report arrives.
    let replies = pane.screen.take_replies();
    if !replies.is_empty() {
        fx.push(Effect::PaneWrite(replies));
    }
}

pub fn exited(m: &mut Model, code: Option<i32>) {
    if let Some(pane) = &mut m.pane {
        pane.exited = Some(code);
    }
    // Nothing left to type into; a lock would hold the keyboard for no one.
    m.pane_locked = false;
}

/// Give the pane the keyboard, if Enter may. False when it did not, so Enter
/// can fall back to folding the row instead.
pub fn lock(m: &mut Model) -> bool {
    if m.can_lock_pane() {
        m.pane_locked = true;
    }
    m.pane_locked
}

/// A key for the child, spelled the way its current modes want it.
pub fn key(m: &mut Model, chord: KeyChord, fx: &mut Vec<Effect>) {
    let Some(pane) = &m.pane else { return };
    if let Some(bytes) = encode_key(chord, pane.screen.input_modes()) {
        fx.push(Effect::PaneWrite(bytes));
    }
}

/// A paste goes to the pane or nowhere.
///
/// Not to an overlay — none takes text yet (M3.7's jump filter will). And not
/// to the tree, deliberately: replayed as keys, a paste would fire whatever
/// bindings its letters happen to hit, and one Enter or Esc in the clipboard
/// would open the pane or quit the app.
pub fn paste(m: &mut Model, text: &str, fx: &mut Vec<Effect>) {
    if !m.pane_locked || !m.overlays.is_empty() {
        return;
    }
    let Some(pane) = &m.pane else { return };
    fx.push(Effect::PaneWrite(encode_paste(
        text,
        pane.screen.input_modes(),
    )));
}
