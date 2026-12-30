//! The arena the tree is built in, and the builder that fills it.
//!
//! Split out of `tree.rs` when that file reached the 500-line limit (Rule 3).
//! The seam is the honest one: this is the *shape* — nodes, their ids and keys,
//! and how a caller declares one — while `tree.rs` is everything derived from
//! that shape, which is where all the behaviour lives.

use crate::harness::{Harness, StatusId, BUILTIN};

use super::Tree;

/// The archive folder's key: up in the range no entity id reaches, well below
/// the few dividers counting down from the very top.
pub const FOLDER_KEY: u64 = u64::MAX - 0xFFFF;

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct NodeId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NodeKind {
    Project,
    Worktree,
    Session,
    /// The archive: a row at the very bottom holding the archived projects,
    /// opened and folded like a project. It starts folded — what is in it is
    /// what somebody wanted out of sight.
    Folder,
    /// A line between two groups of projects, named by its label when it has
    /// one. It takes a row so the scroll and the click maths stay in rows, but
    /// it is never somewhere the cursor can be.
    Divider,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub id: NodeId,
    /// Stable across rebuilds: the entity id for a tree from the daemon, the
    /// position for one built by hand.
    pub key: u64,
    /// A project's listing under the line, not the one above it. A project
    /// with both is two nodes with one key, and this tells them apart.
    pub below: bool,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    pub label: String,
    /// Only a session carries a status of its own. Everything above it shows a
    /// rolled-up one.
    pub status: Option<StatusId>,
    /// The freedoms a session was launched with, as the daemon read them back
    /// out of its argv (T13). `None` for everything that is not a supervised
    /// session, and for one whose CLI was never told.
    pub permission_mode: Option<String>,
    /// The model a session is on, as the daemon last heard it. `None` for
    /// everything that is not a session, and for one nobody knows about.
    pub model: Option<String>,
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
    /// As on the node: only a session has one, and only when it was said.
    pub permission_mode: Option<String>,
    /// As on the node.
    pub model: Option<String>,
    /// True when `status` came from a descendant rather than this node.
    pub rolled_up: bool,
    pub has_children: bool,
    pub collapsed: bool,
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

    /// A line between two groups of projects, as a root of its own. Each one
    /// gets a key of its own, counting down from the top of the range where no
    /// entity id reaches.
    pub fn divider(&mut self, label: &str) -> NodeId {
        let before = self
            .nodes
            .iter()
            .filter(|n| n.kind == NodeKind::Divider)
            .count() as u64;
        self.keyed(u64::MAX - before, None, NodeKind::Divider, label, None)
    }

    /// The archive folder, as a root of its own, under a key no entity id
    /// reaches and no divider takes.
    pub fn folder(&mut self, label: &str) -> NodeId {
        self.keyed(FOLDER_KEY, None, NodeKind::Folder, label, None)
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
            below: false,
            parent,
            kind,
            label: label.to_string(),
            status,
            permission_mode: None,
            model: None,
            children: Vec::new(),
        });
        if let Some(parent) = parent {
            self.nodes[parent.0 as usize].children.push(id);
        }
        id
    }

    /// The project just declared is its listing under the line.
    pub fn below(&mut self, node: NodeId) {
        self.nodes[node.0 as usize].below = true;
    }

    /// What a session was launched with and the model it is on, for the node
    /// just declared. Separate from [`TreeBuilder::keyed`] because every
    /// caller but the one building from the wire has nothing to say here.
    pub fn launched_with(&mut self, node: NodeId, mode: Option<&str>, model: Option<&str>) {
        let node = &mut self.nodes[node.0 as usize];
        node.permission_mode = mode.map(str::to_string);
        node.model = model.map(str::to_string);
    }

    pub fn build(self) -> Tree {
        Tree::with_harness(self.nodes, self.roots, self.harness)
    }
}
