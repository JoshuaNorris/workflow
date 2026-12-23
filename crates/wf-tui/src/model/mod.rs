//! The model: data, and almost no methods.
//!
//! Everything the view draws is reachable from here, and nothing here knows what
//! a `Frame` or a terminal is. The keymap lives here too — it is data, and Q6
//! (rebindable keys) then changes a value rather than a code path.

pub mod flow;
pub mod pane;
pub mod select;
pub mod time;
pub mod tree;
pub mod world;

use crate::harness::{Harness, SessionView};
use crate::input::{KeyChord, Keymap};
use crate::overlay::Overlay;
use crate::theme::{Caps, Theme};
use crate::view::LayoutReport;

pub use pane::Pane;
pub use world::World;

/// Where the connection to the daemon stands.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Link {
    /// Before the first answer. There is no pane yet — unless a test put one
    /// there, which is why this does not stop the lock the way `Down` does.
    Connecting,
    Up,
    /// Lost, or never found, and retrying. Says why, in words for the pane.
    Down(String),
    /// Answering, but built from different code, so nothing can be said to
    /// it. Only ever another machine's: this machine's is replaced instead.
    /// Down for every purpose but the words — the remedy is a rebuild there,
    /// not a network to fix, and "unreachable" sent people looking at ssh.
    OutOfDate(String),
}

impl Link {
    pub fn is_down(&self) -> bool {
        matches!(self, Link::Down(_) | Link::OutOfDate(_))
    }

    /// What a host's row says beside its name while it is not up.
    pub fn mark(&self) -> &'static str {
        match self {
            Link::Connecting => "connecting",
            Link::Up => "no projects",
            Link::Down(_) => "unreachable",
            Link::OutOfDate(_) => "out of date",
        }
    }
}

pub struct Model {
    pub tree: tree::Tree,
    /// What the daemon says exists. The tree is derived from it.
    pub world: World,
    pub link: Link,
    /// Who owns the status vocabulary, the badges and the named actions
    /// (the Layer 4 seam). `&'static` because every harness there will be is
    /// known at startup.
    pub harness: &'static dyn Harness,
    pub theme: Theme,
    pub caps: Caps,
    pub keymap: Keymap,
    /// Topmost is the one with the keyboard, and the only one keys reach.
    pub overlays: Vec<Box<dyn Overlay>>,
    /// The agent pane, when something is attached to it.
    pub pane: Option<Pane>,
    /// True while the agent has the keyboard: Enter on a session sets it, the
    /// hatch and the child's exit clear it. One `bool` rather than a type in
    /// `model/pane.rs`, because that is all it is.
    pub pane_locked: bool,
    /// A session this client asked for and has not seen yet. The daemon says
    /// what it made as soon as it is made, which may be before the row itself
    /// has arrived — so the wish is kept and granted when it does.
    pub pending_select: Option<u64>,
    /// The last chord bound to nothing, for a "that key does nothing" hint.
    /// Recorded, never beeped (D5, stage 5); nothing displays it yet.
    pub last_unhandled: Option<KeyChord>,
    /// How many rows the tree pane held on the last frame. Written by
    /// `apply_layout`, never by the view itself (Rule 1).
    pub tree_height: usize,
    /// The size of the pane's screen area on the last frame, attached or not:
    /// what a session is attached at, so its first frame already fits.
    pub pane_area: Option<(u16, u16)>,
    /// Everything the last frame measured. Where a click or the wheel landed
    /// is decided against this — the frame the user was looking at.
    pub layout: LayoutReport,
    /// While a project is picked up to be moved: the order the projects were
    /// in when it was, which is where Esc puts them back. The order being
    /// shown is the world's own; this is only the way back.
    pub reordering: Option<Vec<wf_core::proto::EntityId>>,
    /// The put-away conversations asked for and not all come yet: every copy
    /// of the project is asked, one per machine, and the list opens once the
    /// last has answered. What lets an answer be told from one nobody asked
    /// this client for.
    pub asked_shelf: Option<ShelfAsk>,
    /// Today so far, as this machine's daemon last said, once a minute. Its
    /// `now` is also the clock anything counting up is drawn against, so a
    /// frame never has to ask the time itself.
    pub today: Option<wf_core::proto::TimeReport>,
    /// The day or week whose time was asked for and has not come yet.
    pub asked_time: Option<time::TimeView>,
}

/// A `u` in flight: which copies of a project have still to say what they
/// have put away, what the others said, and which machines could not be asked.
#[derive(Clone, Debug)]
pub struct ShelfAsk {
    /// The project as the list shows it, for naming it.
    pub project: wf_core::proto::EntityId,
    /// The copies asked and not yet answered.
    pub waiting: Vec<wf_core::proto::EntityId>,
    /// What each copy that answered has put away, with the copy it is on.
    pub found: Vec<(wf_core::proto::EntityId, wf_core::proto::Archived)>,
    /// The machines that could not be asked, or did not answer, by name.
    pub missed: Vec<String>,
}

impl Model {
    pub fn new(tree: tree::Tree, theme: Theme, caps: Caps) -> Model {
        // Whatever the tree was built against — so a tree from `sample` or a
        // test's own harness cannot disagree with the model about what a
        // status means.
        let tree_harness = tree.harness();
        Model {
            tree,
            world: World::default(),
            link: Link::Connecting,
            harness: tree_harness,
            theme,
            caps,
            keymap: Keymap::default(),
            overlays: Vec::new(),
            pane: None,
            pane_locked: false,
            pending_select: None,
            last_unhandled: None,
            tree_height: 0,
            pane_area: None,
            layout: LayoutReport::default(),
            reordering: None,
            asked_shelf: None,
            today: None,
            asked_time: None,
        }
    }

    pub fn with_pane(mut self, pane: Pane) -> Model {
        self.pane = Some(pane);
        self
    }

    /// Whether Enter would give the pane the keyboard: the selection is a
    /// session, the pane has a live child, and the daemon is there to take
    /// the keys. Asked by `update`, which acts on it, and by the footer, which
    /// offers it — one answer, so the hint never promises a key that does
    /// something else.
    pub fn can_lock_pane(&self) -> bool {
        let on_session = self
            .tree
            .rows()
            .get(self.tree.selected_index())
            .is_some_and(|row| row.kind == tree::NodeKind::Session);
        on_session
            && !self.pane_link().is_down()
            && self.pane.as_ref().is_some_and(|p| p.exited.is_none())
    }

    /// Where the connection stands to the daemon that owns the row keyed
    /// `key`: this machine's, unless the key carries another machine's number
    /// (M3.21). Anything that is no machine's row — the line between the two
    /// halves of the list — is this machine's, which is what it always was.
    pub fn link_for(&self, key: u64) -> &Link {
        match crate::hosts::ids::host_of(key) {
            crate::hosts::ids::LOCAL => &self.link,
            host => self.world.host(host).map_or(&self.link, |h| &h.link),
        }
    }

    /// Where the connection stands to the daemon holding the pane's session —
    /// the one keys, scrolling and clicks in the pane go to.
    pub fn pane_link(&self) -> &Link {
        match &self.pane {
            Some(p) => self.link_for(p.session.0),
            None => &self.link,
        }
    }

    /// The same, for the row under the cursor.
    pub fn selected_link(&self) -> &Link {
        if self.tree.is_empty() {
            return &self.link;
        }
        self.link_for(self.tree.node(self.tree.selected()).key)
    }

    /// The other machine the row under the cursor belongs to, by name, or
    /// `None` on this machine's.
    pub fn selected_host(&self) -> Option<&str> {
        if self.tree.is_empty() {
            return None;
        }
        let key = self.tree.node(self.tree.selected()).key;
        self.world
            .host(crate::hosts::ids::host_of(key))
            .map(|h| h.name.as_str())
    }

    /// What the key that goes into a conversation is called, read out of the
    /// map so a sentence that names it cannot go stale when it is rebound.
    pub fn open_key(&self) -> String {
        self.keymap
            .bindings()
            .iter()
            .find(|b| b.action == crate::input::Action::Open)
            .map_or_else(|| "enter".to_string(), |b| b.chord.name())
    }

    /// The status of the session under the cursor, if the cursor is on one.
    ///
    /// Under the waiting mark, not the mark itself: every caller is asking
    /// what the row *is* — saved, open elsewhere, running — and a saved
    /// conversation somebody marked as waiting is still saved.
    pub fn selected_session_status(&self) -> Option<crate::harness::StatusId> {
        let row = self.tree.rows().get(self.tree.selected_index())?;
        if row.kind != tree::NodeKind::Session {
            return None;
        }
        if row.status == Some(crate::harness::WAITING) {
            let key = wf_core::proto::EntityId(self.tree.node(row.id).key);
            return self.world.unmarked(self.harness, key);
        }
        row.status
    }

    /// How the harness would describe the session the pane is showing.
    ///
    /// The pane's own session, found by key — *not* the row under the cursor.
    /// They are usually the same and were the same when this was written, which
    /// is exactly why it was wrong: move the cursor off an attached session and
    /// the pane's notice would start describing a session the pane is not
    /// showing.
    pub fn pane_session(&self) -> Option<SessionView<'_>> {
        let session = self.pane.as_ref()?.session;
        let id = self.tree.find(session.0)?;
        let node = self.tree.node(id);
        Some(SessionView {
            label: &node.label,
            status: node.status,
            permission_mode: node.permission_mode.as_deref(),
            model: node.model.as_deref(),
        })
    }

    /// Derive the tree from the world again, keeping the selection and folds.
    pub fn rebuild_tree(&mut self) {
        let next = self.world.tree(self.harness, self.link.is_down());
        self.tree.replace(next);
        // A session this client started, now that it is really there: put the
        // cursor on it, once, and unfold whatever was hiding it.
        if let Some(key) = self.pending_select {
            if let Some(id) = self.tree.find(key) {
                self.tree.reveal(id);
                self.pending_select = None;
            }
        }
        self.tree.clamp_scroll(self.tree_height);
    }

    /// Apply what the frame measured.
    ///
    /// This is the other half of Rule 1: the view may not clamp the scroll or
    /// resize the pane while drawing, because it only has `&Model`, so the loop
    /// does both here with the rects the view reported. Returns true when the
    /// frame just drawn is stale and should be drawn again before waiting for
    /// input.
    pub fn apply_layout(&mut self, report: &LayoutReport) -> bool {
        self.layout = *report;
        let height = report.tree_viewport.map_or(0, |r| r.height as usize);
        self.tree_height = height;
        let scrolled = self.tree.clamp_scroll(height);
        self.pane_area = report.pane_viewport.map(|r| (r.width, r.height));
        let resized = match (&mut self.pane, report.pane_viewport) {
            (Some(pane), Some(rect)) => pane.fit(rect),
            _ => false,
        };
        // And the topmost overlay hears how much room it got, for the same
        // reason the pane does: it cannot measure itself while drawing.
        let remeasured = match (self.overlays.last_mut(), report.overlay) {
            (Some(top), Some(rect)) => top.measured(rect),
            _ => false,
        };
        scrolled || resized || remeasured
    }
}
