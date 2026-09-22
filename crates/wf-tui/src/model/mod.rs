//! The model: data, and almost no methods.
//!
//! Everything the view draws is reachable from here, and nothing here knows what
//! a `Frame`, a `Rect` or a terminal is.

pub mod status;
pub mod tree;

use crate::theme::{Caps, Theme};
use crate::view::LayoutReport;

pub struct Model {
    pub tree: tree::Tree,
    pub theme: Theme,
    pub caps: Caps,
    /// How many rows the tree pane held on the last frame. Written by
    /// `apply_layout`, never by the view itself (Rule 1).
    pub tree_height: usize,
    pub quit: bool,
}

impl Model {
    pub fn new(tree: tree::Tree, theme: Theme, caps: Caps) -> Model {
        Model {
            tree,
            theme,
            caps,
            tree_height: 0,
            quit: false,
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
