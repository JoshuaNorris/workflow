//! The model: data, and almost no methods.
//!
//! Everything the view draws is reachable from here, and nothing here knows what
//! a `Frame` or a terminal is. The keymap lives here too — it is data, and Q6
//! (rebindable keys) then changes a value rather than a code path.

pub mod pane;
pub mod status;
pub mod tree;

use crate::input::{KeyChord, Keymap};
use crate::overlay::Overlay;
use crate::theme::{Caps, Theme};
use crate::view::LayoutReport;

pub use pane::Pane;

pub struct Model {
    pub tree: tree::Tree,
    pub theme: Theme,
    pub caps: Caps,
    pub keymap: Keymap,
    /// Topmost is the one with the keyboard. Empty until M3.7.
    pub overlays: Vec<Box<dyn Overlay>>,
    /// The agent pane, when something is attached to it.
    pub pane: Option<Pane>,
    /// True while the agent has the keyboard: Enter on a session sets it, the
    /// hatch and the child's exit clear it. One `bool` rather than a type in
    /// `model/pane.rs`, because that is all it is.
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
            pane: None,
            pane_locked: false,
            last_unhandled: None,
            tree_height: 0,
        }
    }

    pub fn with_pane(mut self, pane: Pane) -> Model {
        self.pane = Some(pane);
        self
    }

    /// Whether Enter would give the pane the keyboard: the selection is a
    /// session and the pane has a live child. Asked by `update`, which acts on
    /// it, and by the footer, which offers it — one answer, so the hint never
    /// promises a key that does something else.
    ///
    /// Every session opens the same pane today: the scaffold has one shell, not
    /// one per session. M3.5 attaches the selected session's own.
    pub fn can_lock_pane(&self) -> bool {
        let on_session = self
            .tree
            .rows()
            .get(self.tree.selected_index())
            .is_some_and(|row| row.kind == tree::NodeKind::Session);
        on_session && self.pane.as_ref().is_some_and(|p| p.exited.is_none())
    }

    /// Apply what the frame measured.
    ///
    /// This is the other half of Rule 1: the view may not clamp the scroll or
    /// resize the pane while drawing, because it only has `&Model`, so the loop
    /// does both here with the rects the view reported. Returns true when the
    /// frame just drawn is stale and should be drawn again before waiting for
    /// input.
    pub fn apply_layout(&mut self, report: &LayoutReport) -> bool {
        let height = report.tree_viewport.map_or(0, |r| r.height as usize);
        self.tree_height = height;
        let scrolled = self.tree.clamp_scroll(height);
        let resized = match (&mut self.pane, report.pane_viewport) {
            (Some(pane), Some(rect)) => pane.fit(rect),
            _ => false,
        };
        scrolled || resized
    }
}
