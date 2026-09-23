//! Opening an overlay, and the one action only an overlay produces.
//!
//! Each overlay is built from the model it is about to sit over — the help
//! screen from the keymap and the harness, the jump list from the tree — and
//! neither keeps a reference to it. A snapshot is what makes a daemon delta
//! arriving mid-search harmless.

use crate::model::Model;
use crate::overlay::{Help, Jump};

/// `?`. Opening it twice is the same as opening it once: the second `?` reaches
/// the overlay, which closes on it.
pub fn help(m: &mut Model) {
    let help = Help::new(m);
    m.overlays.push(Box::new(help));
}

/// `/`.
pub fn jump(m: &mut Model) {
    let jump = Jump::new(m);
    m.overlays.push(Box::new(jump));
}

/// Put the cursor on a node by its stable key, unfolding whatever hides it.
///
/// A key that is no longer in the tree does nothing. The jump list is a
/// snapshot, so a session that went away while it was open is not an error —
/// it is the normal case, and leaving the cursor where it is says so better
/// than moving it somewhere arbitrary.
pub fn select(m: &mut Model, key: u64) {
    let Some(id) = m.tree.find(key) else { return };
    m.tree.reveal(id);
    m.tree.clamp_scroll(m.tree_height);
}
