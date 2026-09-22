//! The tree: an arena of nodes, a derived list of visible rows, and a selection
//! that is an id rather than an index (D4).
//!
//! Two rules do most of the work here:
//!
//! * **Rows are derived, never edited.** `Vec<Row>` is rebuilt whenever the
//!   snapshot or the collapse set changes. At hundreds of rows that is free, and
//!   it deletes the whole class of bug where a delta removes a row above the
//!   cursor and the cursor silently moves.
//! * **The shape is ragged.** A session lives either in a worktree we created or
//!   in the project's own working directory, so `project -> worktree -> session`
//!   and `project -> session` both have to render, and rollup has to cross both.

use std::collections::HashSet;

use crate::model::status::{self, StatusId};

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
    collapsed: HashSet<NodeId>,
    selected: NodeId,
    /// First visible row.
    scroll: usize,
    /// Derived from the three fields above.
    rows: Vec<Row>,
}

/// Builds an arena without the caller having to track indices.
#[derive(Default)]
pub struct TreeBuilder {
    nodes: Vec<Node>,
    roots: Vec<NodeId>,
}

impl TreeBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn project(&mut self, label: &str) -> NodeId {
        let id = self.push(None, NodeKind::Project, label, None);
        self.roots.push(id);
        id
    }

    pub fn worktree(&mut self, parent: NodeId, label: &str) -> NodeId {
        self.push(Some(parent), NodeKind::Worktree, label, None)
    }

    pub fn session(&mut self, parent: NodeId, label: &str, status: StatusId) -> NodeId {
        self.push(Some(parent), NodeKind::Session, label, Some(status))
    }

    fn push(
        &mut self,
        parent: Option<NodeId>,
        kind: NodeKind,
        label: &str,
        status: Option<StatusId>,
    ) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node {
            id,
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
        Tree::new(self.nodes, self.roots)
    }
}

impl Tree {
    pub fn new(nodes: Vec<Node>, roots: Vec<NodeId>) -> Tree {
        let selected = roots.first().copied().unwrap_or(NodeId(0));
        let mut tree = Tree {
            nodes,
            roots,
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

    pub fn selected(&self) -> NodeId {
        self.selected
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id.0 as usize]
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

    pub fn select_first(&mut self) {
        if let Some(row) = self.rows.first() {
            self.selected = row.id;
        }
    }

    pub fn select_last(&mut self) {
        if let Some(row) = self.rows.last() {
            self.selected = row.id;
        }
    }

    pub fn select_page(&mut self, pages: isize, page_height: usize) {
        let step = page_height.max(1) as isize;
        let last = self.rows.len().saturating_sub(1) as isize;
        let target = (self.selected_index() as isize + pages * step).clamp(0, last);
        if let Some(row) = self.rows.get(target as usize) {
            self.selected = row.id;
        }
    }

    // -- collapse ----------------------------------------------------------

    /// `h` / left: fold the selection if it is an open parent, otherwise step out
    /// to its parent. The second half is what makes `h` usable as "go up a
    /// level" without spending a second key on it.
    pub fn collapse_or_parent(&mut self) {
        let id = self.selected;
        if self.has_children(id) && !self.collapsed.contains(&id) {
            self.collapsed.insert(id);
            self.rebuild();
        } else if let Some(parent) = self.node(id).parent {
            self.selected = parent;
        }
    }

    /// `l` / right: unfold the selection, or step into it if it is already open.
    pub fn expand_or_child(&mut self) {
        let id = self.selected;
        if !self.has_children(id) {
            return;
        }
        if self.collapsed.remove(&id) {
            self.rebuild();
        } else if let Some(&first) = self.node(id).children.first() {
            self.selected = first;
        }
    }

    /// Enter: a plain toggle.
    pub fn toggle(&mut self) {
        let id = self.selected;
        if !self.has_children(id) {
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
        if !self.rows.iter().any(|r| r.id == self.selected) {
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
                    Some(b) => status::rank(candidate) > status::rank(b),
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
