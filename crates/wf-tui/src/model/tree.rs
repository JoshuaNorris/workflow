//! The tree: an arena of nodes, a derived list of visible rows, and a selection
//! that is an id rather than an index (D4).
//!
//! Two rules do most of the work here:
//!
//! * **Rows are derived, never edited.** `Vec<Row>` is rebuilt whenever the
//!   snapshot or the collapse set changes. At hundreds of rows that is free, and
//!   it deletes the whole class of bug where a delta removes a row above the
//!   cursor and the cursor silently moves.
//! * **Nodes have stable keys.** A `NodeId` is an arena index and is only good
//!   for one build; the key is the daemon's entity id. When a snapshot or a
//!   delta rebuilds the tree, [`Tree::replace`] carries the selection and the
//!   folds across by key, so a change elsewhere in the tree never moves you.
//! * **The shape is ragged.** A session lives either in a worktree we created or
//!   in the project's own working directory, so `project -> worktree -> session`
//!   and `project -> session` both have to render, and rollup has to cross both.

use std::collections::HashSet;

use crate::harness::{Harness, StatusId, BUILTIN};

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct NodeId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeKind {
    Project,
    Worktree,
    Session,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: NodeId,
    /// Stable across rebuilds: the entity id for a tree from the daemon, the
    /// position for one built by hand.
    pub key: u64,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    pub label: String,
    /// Only a session carries a status of its own. Everything above it shows a
    /// rolled-up one.
    pub status: Option<StatusId>,
    pub children: Vec<NodeId>,
}

/// One visible line: everything the view needs, and nothing it would have to
/// walk the arena to find.
#[derive(Clone, Debug)]
pub struct Row {
    pub id: NodeId,
    pub depth: u8,
    pub kind: NodeKind,
    pub label: String,
    /// Own status for a session, rolled up for a parent; `None` only for a
    /// parent with nothing under it.
    pub status: Option<StatusId>,
    /// True when `status` came from a descendant rather than this node.
    pub rolled_up: bool,
    pub has_children: bool,
    pub collapsed: bool,
}

pub struct Tree {
    /// Arena; `NodeId(i)` indexes it directly.
    nodes: Vec<Node>,
    roots: Vec<NodeId>,
    /// Who owns the status vocabulary. The tree needs it for one thing only —
    /// the rank that decides what a folded parent's dot says — and holding it
    /// here is what keeps `rebuild` from having to borrow the model back.
    harness: &'static dyn Harness,
    collapsed: HashSet<NodeId>,
    selected: NodeId,
    /// First visible row.
    scroll: usize,
    /// Derived from the three fields above.
    rows: Vec<Row>,
}

/// Builds an arena without the caller having to track indices.
pub struct TreeBuilder {
    nodes: Vec<Node>,
    roots: Vec<NodeId>,
    harness: &'static dyn Harness,
}

impl Default for TreeBuilder {
    fn default() -> Self {
        TreeBuilder {
            nodes: Vec::new(),
            roots: Vec::new(),
            harness: BUILTIN,
        }
    }
}

impl TreeBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Build against a harness other than the built-in one.
    pub fn harness(mut self, harness: &'static dyn Harness) -> Self {
        self.harness = harness;
        self
    }

    pub fn project(&mut self, label: &str) -> NodeId {
        let key = self.nodes.len() as u64;
        self.keyed(key, None, NodeKind::Project, label, None)
    }

    pub fn worktree(&mut self, parent: NodeId, label: &str) -> NodeId {
        let key = self.nodes.len() as u64;
        self.keyed(key, Some(parent), NodeKind::Worktree, label, None)
    }

    pub fn session(&mut self, parent: NodeId, label: &str, status: StatusId) -> NodeId {
        let key = self.nodes.len() as u64;
        self.keyed(key, Some(parent), NodeKind::Session, label, Some(status))
    }

    /// Any node, with a key of the caller's choosing. A node without a parent
    /// is a root.
    pub fn keyed(
        &mut self,
        key: u64,
        parent: Option<NodeId>,
        kind: NodeKind,
        label: &str,
        status: Option<StatusId>,
    ) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        if parent.is_none() {
            self.roots.push(id);
        }
        self.nodes.push(Node {
            id,
            key,
            parent,
            kind,
            label: label.to_string(),
            status,
            children: Vec::new(),
        });
        if let Some(parent) = parent {
            self.nodes[parent.0 as usize].children.push(id);
        }
        id
    }

    pub fn build(self) -> Tree {
        Tree::with_harness(self.nodes, self.roots, self.harness)
    }
}

impl Tree {
    pub fn new(nodes: Vec<Node>, roots: Vec<NodeId>) -> Tree {
        Tree::with_harness(nodes, roots, BUILTIN)
    }

    pub fn with_harness(
        nodes: Vec<Node>,
        roots: Vec<NodeId>,
        harness: &'static dyn Harness,
    ) -> Tree {
        let selected = roots.first().copied().unwrap_or(NodeId(0));
        let mut tree = Tree {
            nodes,
            roots,
            harness,
            collapsed: HashSet::new(),
            selected,
            scroll: 0,
            rows: Vec::new(),
        };
        tree.rebuild();
        tree
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn harness(&self) -> &'static dyn Harness {
        self.harness
    }

    /// Every node there is, visible or folded away.
    ///
    /// The rows are what is on screen; this is what exists. The jump list wants
    /// the second — a session you folded out of sight an hour ago is exactly
    /// the one you cannot reach any other way.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn selected(&self) -> NodeId {
        self.selected
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The selected node's key; `None` in an empty tree.
    pub fn selected_key(&self) -> Option<u64> {
        self.nodes.get(self.selected.0 as usize).map(|n| n.key)
    }

    pub fn find(&self, key: u64) -> Option<NodeId> {
        self.nodes.iter().find(|n| n.key == key).map(|n| n.id)
    }

    /// The first session at or beneath `id`, in tree order.
    pub fn first_session(&self, id: NodeId) -> Option<NodeId> {
        let node = self.node(id);
        if node.kind == NodeKind::Session {
            return Some(id);
        }
        node.children.iter().find_map(|&c| self.first_session(c))
    }

    /// Whether `id` is `ancestor` or sits beneath it.
    pub fn is_within(&self, id: NodeId, ancestor: NodeId) -> bool {
        let mut at = Some(id);
        while let Some(node) = at {
            if node == ancestor {
                return true;
            }
            at = self.node(node).parent;
        }
        false
    }

    /// Take `next`'s nodes, keeping what the user did to this tree: the
    /// selection, the folds and the scroll, matched up by key.
    ///
    /// A selection whose node has gone moves to its nearest ancestor that is
    /// still there, and to the first row when none is.
    pub fn replace(&mut self, mut next: Tree) {
        let mut want = self.selected_key().map(|_| self.selected);
        let mut selected = None;
        while let (Some(id), None) = (want, selected) {
            selected = next.find(self.node(id).key);
            want = self.node(id).parent;
        }
        if let Some(id) = selected {
            next.selected = id;
        }
        next.collapsed = self
            .collapsed
            .iter()
            .filter_map(|&id| next.find(self.node(id).key))
            .collect();
        next.scroll = self.scroll;
        next.rebuild();
        *self = next;
    }

    /// Where the selection sits among the visible rows. Resolved on demand, so a
    /// row appearing or disappearing above it cannot move it.
    pub fn selected_index(&self) -> usize {
        self.rows
            .iter()
            .position(|r| r.id == self.selected)
            .unwrap_or(0)
    }

    // -- selection ---------------------------------------------------------

    pub fn select_next(&mut self) {
        let i = self.selected_index();
        if i + 1 < self.rows.len() {
            self.selected = self.rows[i + 1].id;
        }
    }

    pub fn select_prev(&mut self) {
        let i = self.selected_index();
        if i > 0 {
            self.selected = self.rows[i - 1].id;
        }
    }

    /// Select the `index`th visible row, if there is one.
    pub fn select_row(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            self.selected = row.id;
        }
    }

    /// Put the cursor on `id`, unfolding every parent that hides it.
    ///
    /// The jump list's landing: a session three folds deep is exactly the one
    /// you could not reach with the arrows, so arriving at a row that is not
    /// visible would be no arrival at all.
    pub fn reveal(&mut self, id: NodeId) {
        let mut at = self.node(id).parent;
        let mut unfolded = false;
        while let Some(parent) = at {
            unfolded |= self.collapsed.remove(&parent);
            at = self.node(parent).parent;
        }
        self.selected = id;
        if unfolded {
            self.rebuild();
        }
    }

    // -- collapse ----------------------------------------------------------

    /// Left: fold the selection if it is an open parent, otherwise step out to
    /// its parent. The second half is what makes one key do "go up a level"
    /// without spending a second one on it.
    pub fn collapse_or_parent(&mut self) {
        if self.is_empty() {
            return;
        }
        let id = self.selected;
        if self.has_children(id) && !self.collapsed.contains(&id) {
            self.collapsed.insert(id);
            self.rebuild();
        } else if let Some(parent) = self.node(id).parent {
            self.selected = parent;
        }
    }

    /// Right: unfold the selection, or step into it if it is already open.
    pub fn expand_or_child(&mut self) {
        let id = self.selected;
        if self.is_empty() || !self.has_children(id) {
            return;
        }
        if self.collapsed.remove(&id) {
            self.rebuild();
        } else if let Some(&first) = self.node(id).children.first() {
            self.selected = first;
        }
    }

    /// `v`: fold every parent in the tree, leaving the projects.
    ///
    /// Selection is handled by `rebuild`, which surfaces a hidden cursor to the
    /// ancestor that hid it — so this lands you on the project you were under
    /// rather than at row 0.
    pub fn collapse_all(&mut self) {
        self.collapsed = self
            .nodes
            .iter()
            .filter(|n| !n.children.is_empty())
            .map(|n| n.id)
            .collect();
        self.rebuild();
    }

    /// `z`: unfold everything.
    pub fn expand_all(&mut self) {
        self.collapsed.clear();
        self.rebuild();
    }

    /// Enter: a plain toggle.
    pub fn toggle(&mut self) {
        let id = self.selected;
        if self.is_empty() || !self.has_children(id) {
            return;
        }
        if !self.collapsed.remove(&id) {
            self.collapsed.insert(id);
        }
        self.rebuild();
    }

    pub fn is_collapsed(&self, id: NodeId) -> bool {
        self.collapsed.contains(&id)
    }

    pub fn has_children(&self, id: NodeId) -> bool {
        !self.node(id).children.is_empty()
    }

    // -- scrolling ---------------------------------------------------------

    /// Keep the selection inside a viewport of `height` rows, and never leave
    /// blank space below a list long enough to fill it.
    ///
    /// Returns whether anything moved: the caller uses that to decide whether the
    /// frame it just drew is already stale.
    pub fn clamp_scroll(&mut self, height: usize) -> bool {
        let before = self.scroll;
        if height == 0 || self.rows.is_empty() {
            self.scroll = 0;
            return before != self.scroll;
        }
        let selected = self.selected_index();
        if selected < self.scroll {
            self.scroll = selected;
        } else if selected >= self.scroll + height {
            self.scroll = selected + 1 - height;
        }
        let max_scroll = self.rows.len().saturating_sub(height);
        self.scroll = self.scroll.min(max_scroll);
        before != self.scroll
    }

    /// Move the viewport `delta` rows, down when positive — the wheel. The
    /// selection is carried along when it would leave the viewport, rather
    /// than the viewport being pulled back to it by the next clamp.
    pub fn scroll_by(&mut self, delta: isize, height: usize) {
        if height == 0 || self.rows.is_empty() {
            return;
        }
        let max_scroll = self.rows.len().saturating_sub(height);
        self.scroll = self.scroll.saturating_add_signed(delta).min(max_scroll);
        let last = (self.scroll + height).min(self.rows.len()) - 1;
        let selected = self.selected_index().clamp(self.scroll, last);
        self.selected = self.rows[selected].id;
    }

    // -- derived state -----------------------------------------------------

    fn rebuild(&mut self) {
        let roots = self.roots.clone();
        let mut rows = Vec::with_capacity(self.nodes.len());
        for root in roots {
            self.flatten(root, 0, &mut rows);
        }
        self.rows = rows;

        // A collapse can swallow the selection. Walk back up to the ancestor
        // that hid it rather than dropping the cursor at row 0.
        if !self.is_empty() && !self.rows.iter().any(|r| r.id == self.selected) {
            let mut id = self.selected;
            while let Some(parent) = self.node(id).parent {
                id = parent;
                if self.rows.iter().any(|r| r.id == id) {
                    break;
                }
            }
            self.selected = id;
        }
    }

    fn flatten(&self, id: NodeId, depth: u8, rows: &mut Vec<Row>) {
        let node = self.node(id);
        let (status, rolled_up) = self.effective_status(id);
        let collapsed = self.collapsed.contains(&id);
        rows.push(Row {
            id,
            depth,
            kind: node.kind,
            label: node.label.clone(),
            status,
            rolled_up,
            has_children: !node.children.is_empty(),
            collapsed,
        });
        if collapsed {
            return;
        }
        for &child in &node.children {
            self.flatten(child, depth + 1, rows);
        }
    }

    /// A node's own status, or the highest-ranked one beneath it.
    ///
    /// Rollup runs over the whole subtree, not the visible rows: folding a
    /// project is exactly when its dot has to speak for what is under it.
    fn effective_status(&self, id: NodeId) -> (Option<StatusId>, bool) {
        let node = self.node(id);
        if let Some(own) = node.status {
            return (Some(own), false);
        }
        let mut best: Option<StatusId> = None;
        for &child in &node.children {
            let (child_status, _) = self.effective_status(child);
            if let Some(candidate) = child_status {
                let beats = match best {
                    Some(b) => self.harness.rank(candidate) > self.harness.rank(b),
                    None => true,
                };
                if beats {
                    best = Some(candidate);
                }
            }
        }
        (best, best.is_some())
    }
}
