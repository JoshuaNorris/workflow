//! The model: data, and almost no methods.
//!
//! Everything the view draws is reachable from here, and nothing here knows what
//! a `Frame`, a `Rect` or a terminal is. The keymap lives here too — it is data,
//! and Q6 (rebindable keys) then changes a value rather than a code path.

pub mod status;
pub mod tree;

use crate::input::{KeyChord, Keymap};
use crate::overlay::Overlay;
use crate::theme::{Caps, Theme};
use crate::view::LayoutReport;

pub struct Model {
    pub tree: tree::Tree,
    pub theme: Theme,
    pub caps: Caps,
    pub keymap: Keymap,
    /// Topmost is the one with the keyboard. Empty until M3.7.
    pub overlays: Vec<Box<dyn Overlay>>,
    /// True while the agent has the keyboard. Nothing sets it until M3.4 — the
    /// pane it belongs to arrives at M3.3 — but the routing chain asks it on
    /// every key, so the stage is live rather than pencilled in.
    pub pane_locked: bool,
    /// The last chord bound to nothing, for a "that key does nothing" hint.
    /// Recorded, never beeped (D5, stage 5); nothing displays it yet.
    pub last_unhandled: Option<KeyChord>,
    /// How many rows the tree pane held on the last frame. Written by
    /// `apply_layout`, never by the view itself (Rule 1).
    pub tree_height: usize,
}

impl Model {
    pub fn new(tree: tree::Tree, theme: Theme, caps: Caps) -> Model {
        Model {
            tree,
            theme,
            caps,
            keymap: Keymap::default(),
            overlays: Vec::new(),
            pane_locked: false,
            last_unhandled: None,
            tree_height: 0,
        }
    }

    /// Apply what the frame measured.
    ///
    /// This is the other half of Rule 1: the view may not clamp the scroll while
    /// drawing, because it only has `&Model`, so the loop does it here with the
    /// rect the view reported. Returns true when the frame just drawn is stale
    /// and should be drawn again before waiting for input.
    pub fn apply_layout(&mut self, report: &LayoutReport) -> bool {
        let height = report.tree_viewport.map_or(0, |r| r.height as usize);
        self.tree_height = height;
        self.tree.clamp_scroll(height)
    }
}
