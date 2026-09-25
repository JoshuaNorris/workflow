//! What the daemon has said exists: the entities from the last snapshot, with
//! every change since applied.
//!
//! Flat, as they arrive. The tree is derived from this — never edited — so a
//! delta is "change the world, rebuild the tree", and the selection and folds
//! carry across by key ([`Tree::replace`]).

use std::collections::BTreeMap;

use wf_core::proto::{Entity, EntityId, Worktree};

use crate::harness::{Harness, StatusId};
use crate::model::tree::{NodeKind, Tree, TreeBuilder};

#[derive(Default)]
pub struct World {
    /// By id, which is creation order — the order the tree shows them in.
    entities: BTreeMap<EntityId, Entity>,
}

impl World {
    pub fn replace(&mut self, entities: Vec<Entity>) {
        self.entities = entities.into_iter().map(|e| (e.id(), e)).collect();
    }

    pub fn upsert(&mut self, entity: Entity) {
        self.entities.insert(entity.id(), entity);
    }

    pub fn remove(&mut self, id: EntityId) {
        self.entities.remove(&id);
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
    pub fn tree(&self, harness: &'static dyn Harness, offline: bool) -> Tree {
        let mut b = TreeBuilder::new().harness(harness);
        for project in self.entities.values() {
            let Entity::Project(p) = project else {
                continue;
            };
            let node = b.keyed(p.id.0, None, NodeKind::Project, &p.name, None);
            for child in self.entities.values() {
                match child {
                    Entity::Worktree(w) if w.project == p.id => {
                        let wt = b.keyed(w.id.0, Some(node), NodeKind::Worktree, &w.name, None);
                        self.sessions_under(&mut b, harness, w.id, wt, offline);
                    }
                    _ => {}
                }
            }
            // Sessions in the project's own directory, after its worktrees.
            self.sessions_under(&mut b, harness, p.id, node, offline);
        }
        b.build()
    }

    fn sessions_under(
        &self,
        b: &mut TreeBuilder,
        harness: &'static dyn Harness,
        parent: EntityId,
        node: crate::model::tree::NodeId,
        offline: bool,
    ) {
        for entity in self.entities.values() {
            let Entity::Session(s) = entity else { continue };
            if s.parent != parent {
                continue;
            }
            let status = if offline {
                harness.disconnected().id
            } else {
                resolve(harness, &s.status)
            };
            let row = b.keyed(s.id.0, Some(node), NodeKind::Session, &s.name, Some(status));
            b.launched_with(row, s.permission_mode.as_deref());
        }
    }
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
        })
    }

    fn labels(tree: &Tree) -> Vec<(u8, String)> {
        tree.rows()
            .iter()
            .map(|r| (r.depth, r.label.clone()))
            .collect()
    }

    #[test]
    fn the_ragged_shape_comes_through() {
        let mut world = World::default();
        world.replace(vec![
            project(1, "workflow"),
            worktree(2, 1, "feat/x"),
            session(3, 2, "in a worktree", "running"),
            session(4, 1, "in the checkout", "fresh"),
        ]);
        assert_eq!(
            labels(&world.tree(harness::BUILTIN, false)),
            [
                (0, "workflow".to_string()),
                (1, "feat/x".to_string()),
                (2, "in a worktree".to_string()),
                (1, "in the checkout".to_string()),
            ]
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
