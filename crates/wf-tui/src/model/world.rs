//! What the daemon has said exists: the entities from the last snapshot, with
//! every change since applied.
//!
//! Flat, as they arrive. The tree is derived from this — never edited — so a
//! delta is "change the world, rebuild the tree", and the selection and folds
//! carry across by key ([`Tree::replace`]).

use std::collections::BTreeMap;

use wf_core::proto::{Entity, EntityId, Project, Session, Worktree};

use crate::harness::{Harness, StatusId};
use crate::model::tree::{NodeKind, Tree, TreeBuilder};

#[derive(Default)]
pub struct World {
    /// By id, for looking one up.
    entities: BTreeMap<EntityId, Entity>,
    /// The projects, in the order the tree shows them: the daemon's, which is
    /// the one somebody chose — not creation order, which is only where a new
    /// one starts.
    order: Vec<EntityId>,
}

impl World {
    pub fn replace(&mut self, entities: Vec<Entity>) {
        self.order = entities
            .iter()
            .filter(|e| matches!(e, Entity::Project(_)))
            .map(Entity::id)
            .collect();
        self.entities = entities.into_iter().map(|e| (e.id(), e)).collect();
    }

    pub fn upsert(&mut self, entity: Entity) {
        if matches!(entity, Entity::Project(_)) && !self.order.contains(&entity.id()) {
            self.order.push(entity.id());
        }
        self.entities.insert(entity.id(), entity);
    }

    pub fn remove(&mut self, id: EntityId) {
        self.order.retain(|p| *p != id);
        self.entities.remove(&id);
    }

    /// The projects, first to last.
    pub fn project_order(&self) -> Vec<EntityId> {
        self.order.clone()
    }

    /// Show the projects in this order. One not named keeps its place after
    /// the ones that are, and a name that is not a project here is ignored.
    pub fn set_project_order(&mut self, order: &[EntityId]) {
        let mut next: Vec<EntityId> = Vec::with_capacity(self.order.len());
        for id in order {
            if self.order.contains(id) && !next.contains(id) {
                next.push(*id);
            }
        }
        for id in &self.order {
            if !next.contains(id) {
                next.push(*id);
            }
        }
        self.order = next;
    }

    /// Move a project one place up or down the list. False at either end, or
    /// for something that is not a project.
    ///
    /// "Place" means among the projects on its side of the line: the next one
    /// in the same group. Swapping with a neighbour across the line would
    /// change nothing anyone can see, because the sessions decide the side.
    pub fn shift_project(
        &mut self,
        id: EntityId,
        down: bool,
        harness: &'static dyn Harness,
        offline: bool,
    ) -> bool {
        let Some(at) = self.order.iter().position(|p| *p == id) else {
            return false;
        };
        let group = self.is_active(id, harness, offline);
        let same = |i: &usize| self.is_active(self.order[*i], harness, offline) == group;
        let to = if down {
            (at + 1..self.order.len()).find(same)
        } else {
            (0..at).rev().find(same)
        };
        let Some(to) = to else {
            return false;
        };
        let moved = self.order.remove(at);
        self.order.insert(to, moved);
        true
    }

    /// Whether this project has a session that is not waiting, as the tree
    /// would draw it. Those projects sit above the line; a project with no
    /// sessions, or only waiting ones, sits below it.
    pub fn is_active(
        &self,
        project: EntityId,
        harness: &'static dyn Harness,
        offline: bool,
    ) -> bool {
        self.entities.values().any(|e| match e {
            Entity::Session(s) if self.belongs_to(s.parent, project) => {
                self.status_of(harness, s, offline) != crate::harness::WAITING
            }
            _ => false,
        })
    }

    pub fn contains(&self, id: EntityId) -> bool {
        self.entities.contains_key(&id)
    }

    /// A worktree in full. The tree carries a name and a status, which is all
    /// drawing needs; whether we may remove a checkout is not a drawing
    /// question, and the answer is only here.
    pub fn worktree(&self, id: EntityId) -> Option<&Worktree> {
        match self.entities.get(&id) {
            Some(Entity::Worktree(w)) => Some(w),
            _ => None,
        }
    }

    /// A project in full. The tree carries a name; whether the project is set
    /// up for a checkout per task is not a drawing question.
    pub fn project(&self, id: EntityId) -> Option<&Project> {
        match self.entities.get(&id) {
            Some(Entity::Project(p)) => Some(p),
            _ => None,
        }
    }

    /// The checkout a session runs in, when it runs in one rather than in the
    /// project's own folder. The tree no longer has a row for it, so this is
    /// how "put this task's checkout away" finds it.
    pub fn checkout_of(&self, session: EntityId) -> Option<&Worktree> {
        let Some(Entity::Session(Session { parent, .. })) = self.entities.get(&session) else {
            return None;
        };
        self.worktree(*parent)
    }

    /// Whether this session carries the waiting mark, whatever it is drawn as.
    pub fn is_waiting(&self, session: EntityId) -> bool {
        matches!(
            self.entities.get(&session),
            Some(Entity::Session(Session { waiting: true, .. }))
        )
    }

    /// How many checkouts under this project this app cut, and so may put
    /// away. What the forget confirmation needs to know before it can offer
    /// anything: a project with none keeps the dialog it has always had.
    pub fn ours_under(&self, project: EntityId) -> usize {
        self.entities
            .values()
            .filter(|e| matches!(e, Entity::Worktree(w) if w.project == project && w.ours))
            .count()
    }

    /// The tree to show. `offline` shows every session as disconnected: the
    /// last word from the daemon is not a status anyone should trust once the
    /// daemon has stopped answering.
    ///
    /// The harness comes in rather than being reached for, because it decides
    /// what the wire's status strings mean — and what "disconnected" is called
    /// in its own vocabulary.
    ///
    /// **A project, and under it every conversation it has — one level, newest
    /// first.** A checkout is where a session happens to run, not something
    /// there is a reason to pick between, so it has no row: a session in one is
    /// listed under its project like any other. The daemon still has the
    /// checkout and [`World::checkout_of`] still finds it.
    pub fn tree(&self, harness: &'static dyn Harness, offline: bool) -> Tree {
        let mut b = TreeBuilder::new().harness(harness);
        // Above the line: a project with a session that is not waiting. Below
        // it: no sessions, or only waiting ones. Each side keeps the order the
        // projects were put in, and the line is only drawn when both sides
        // have something on them.
        let (active, idle): (Vec<&Project>, Vec<&Project>) = self
            .order
            .iter()
            .filter_map(|id| self.project(*id))
            .partition(|p| self.is_active(p.id, harness, offline));
        for p in &active {
            self.project_rows(&mut b, harness, p, offline);
        }
        if !active.is_empty() && !idle.is_empty() {
            b.divider();
        }
        for p in &idle {
            self.project_rows(&mut b, harness, p, offline);
        }
        b.build()
    }

    /// A project and, under it, its conversations.
    fn project_rows(
        &self,
        b: &mut TreeBuilder,
        harness: &'static dyn Harness,
        p: &Project,
        offline: bool,
    ) {
        // Which account it runs as, beside its name: the same folder name
        // under two accounts is two different lists.
        let label = if p.account.is_empty() {
            p.name.clone()
        } else {
            format!("{} ({})", p.name, p.account)
        };
        let node = b.keyed(p.id.0, None, NodeKind::Project, &label, None);
        let mut sessions: Vec<&Session> = self
            .entities
            .values()
            .filter_map(|e| match e {
                Entity::Session(s) if self.belongs_to(s.parent, p.id) => Some(s),
                _ => None,
            })
            .collect();
        // Most recently moved first; ties are the newer row, which is the
        // order a person started them in, backwards. `updated` is 0 for a
        // row nobody dated, and those sink below ones somebody did.
        sessions.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
        for s in sessions {
            self.session_row(b, harness, s, node, offline);
        }
    }

    /// Whether something's parent is this project, or a checkout of it.
    fn belongs_to(&self, parent: EntityId, project: EntityId) -> bool {
        parent == project || self.worktree(parent).is_some_and(|w| w.project == project)
    }

    fn session_row(
        &self,
        b: &mut TreeBuilder,
        harness: &'static dyn Harness,
        s: &Session,
        node: crate::model::tree::NodeId,
        offline: bool,
    ) {
        let status = self.status_of(harness, s, offline);
        let row = b.keyed(s.id.0, Some(node), NodeKind::Session, &s.name, Some(status));
        b.launched_with(row, s.permission_mode.as_deref());
    }

    /// What the tree draws for this session: the one answer both the dot and
    /// the side of the line are read from.
    fn status_of(&self, harness: &'static dyn Harness, s: &Session, offline: bool) -> StatusId {
        if offline {
            harness.disconnected().id
        } else if s.waiting && covers(&s.status) {
            crate::harness::WAITING
        } else {
            resolve(harness, &s.status)
        }
    }
}

/// The states a waiting mark paints over: the quiet ones. A session that is
/// running, broken, asking for something, or gone says so instead, because
/// hiding any of those behind a mark set earlier would hide the news.
fn covers(status: &str) -> bool {
    use wf_core::status;
    matches!(
        status,
        status::FRESH | status::FINISHED | status::FINISHED_UNREAD | status::STALLED | status::PAST
    )
}

/// The wire carries a status as a string; the harness's table holds
/// `&'static str`s. An id the harness does not know becomes its lowest-ranked
/// one, which is the same answer `Harness::status` gives.
fn resolve(harness: &'static dyn Harness, id: &str) -> StatusId {
    harness
        .statuses()
        .iter()
        .find(|k| k.id == id)
        .map_or_else(|| harness.unknown().id, |k| k.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness;
    use wf_core::proto::{Project, Session, Worktree};

    fn project(id: u64, name: &str) -> Entity {
        Entity::Project(Project {
            id: EntityId(id),
            name: name.into(),
            path: String::new(),
            isolated: false,
            account: String::new(),
            pinned: false,
        })
    }

    fn worktree(id: u64, project: u64, name: &str) -> Entity {
        Entity::Worktree(Worktree {
            id: EntityId(id),
            project: EntityId(project),
            name: name.into(),
            path: String::new(),
            ours: true,
        })
    }

    fn session(id: u64, parent: u64, name: &str, status: &str) -> Entity {
        Entity::Session(Session {
            id: EntityId(id),
            parent: EntityId(parent),
            name: name.into(),
            status: status.into(),
            permission_mode: None,
            waiting: false,
            updated: 0,
        })
    }

    fn dated(id: u64, parent: u64, name: &str, updated: u64) -> Entity {
        match session(id, parent, name, "saved") {
            Entity::Session(s) => Entity::Session(Session { updated, ..s }),
            other => other,
        }
    }

    fn labels(tree: &Tree) -> Vec<(u8, String)> {
        tree.rows()
            .iter()
            .map(|r| (r.depth, r.label.clone()))
            .collect()
    }

    #[test]
    fn a_project_lists_its_sessions_and_the_checkout_between_is_not_a_row() {
        let mut world = World::default();
        world.replace(vec![
            project(1, "workflow"),
            worktree(2, 1, "feat/x"),
            session(3, 2, "in a worktree", "running"),
            session(4, 1, "in the checkout", "fresh"),
        ]);
        let tree = world.tree(harness::BUILTIN, false);
        // Newest row first when nobody has dated either.
        assert_eq!(
            labels(&tree),
            [
                (0, "workflow".to_string()),
                (1, "in the checkout".to_string()),
                (1, "in a worktree".to_string()),
            ]
        );
        // The checkout is still findable from the session that runs in it.
        assert_eq!(
            world.checkout_of(EntityId(3)).map(|w| w.name.as_str()),
            Some("feat/x")
        );
        assert!(world.checkout_of(EntityId(4)).is_none());
    }

    #[test]
    fn the_most_recently_moved_conversation_is_first() {
        let mut world = World::default();
        world.replace(vec![
            project(1, "p"),
            dated(2, 1, "old", 100),
            dated(3, 1, "newest", 300),
            dated(4, 1, "middle", 200),
        ]);
        let names: Vec<_> = labels(&world.tree(harness::BUILTIN, false))
            .into_iter()
            .skip(1)
            .map(|(_, l)| l)
            .collect();
        assert_eq!(names, ["newest", "middle", "old"]);
    }

    #[test]
    fn projects_are_listed_in_the_order_they_were_put_in() {
        let mut world = World::default();
        world.replace(vec![project(1, "a"), project(2, "b"), project(3, "c")]);
        assert!(world.shift_project(EntityId(3), false, harness::BUILTIN, false));
        assert!(world.shift_project(EntityId(3), false, harness::BUILTIN, false));
        let names: Vec<_> = labels(&world.tree(harness::BUILTIN, false))
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(names, ["c", "a", "b"]);
        // The ends are the ends.
        assert!(!world.shift_project(EntityId(3), false, harness::BUILTIN, false));
        assert!(!world.shift_project(EntityId(2), true, harness::BUILTIN, false));
        // A project added later starts at the bottom, wherever the rest are.
        world.upsert(project(4, "d"));
        assert_eq!(world.project_order().last(), Some(&EntityId(4)));
        // And an order that leaves one out does not lose it.
        world.set_project_order(&[EntityId(2), EntityId(9)]);
        assert_eq!(
            world.project_order(),
            [EntityId(2), EntityId(3), EntityId(1), EntityId(4)]
        );
    }

    #[test]
    fn offline_every_session_is_disconnected() {
        let mut world = World::default();
        world.replace(vec![project(1, "p"), session(2, 1, "s", "running")]);
        let tree = world.tree(harness::BUILTIN, true);
        assert_eq!(tree.rows()[1].status, Some(harness::DISCONNECTED));
    }

    #[test]
    fn an_unknown_status_is_idle_rather_than_an_error() {
        let mut world = World::default();
        world.replace(vec![project(1, "p"), session(2, 1, "s", "who-knows")]);
        assert_eq!(
            world.tree(harness::BUILTIN, false).rows()[1].status,
            Some(harness::FRESH)
        );
    }
}
