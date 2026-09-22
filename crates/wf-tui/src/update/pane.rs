//! What the pane's child said, applied to its screen.

use crate::model::Model;
use crate::msg::Effect;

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
