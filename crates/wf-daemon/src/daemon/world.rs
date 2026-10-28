//! The rows a client sees, the stream of changes to them, and the half of
//! both that outlives the process.
//!
//! One question, asked three ways: **what is there, what just changed, and
//! what will the next daemon find?** Everything here is the entity list and
//! the broadcast beside it — making a row, changing one, taking one away, and
//! writing the keepable part out to a [`Store`](crate::store::Store).
//!
//! **The one invariant worth stating.** Every change is made and broadcast
//! under the world lock, and [`Daemon::subscribe`] takes its snapshot and
//! joins the broadcast under that same lock — so a client can neither miss a
//! change nor see one twice. That is also why the sender is a private field
//! with [`Daemon::announce`] in front of it rather than a `pub(crate)` field:
//! sending is safe from anywhere, and subscribing is not.
//!
//! Sessions are rows like any other here. What makes them different is that
//! they are not written down: their processes die with the daemon, so the next
//! one would find a list of things that are not running.

use tokio::sync::broadcast;

use wf_core::proto::{Entity, EntityId, Event};

use crate::daemon::Daemon;
use crate::store::Saved;

/// Everything the daemon knows about, and the counter that names the next one.
#[derive(Default)]
pub(super) struct World {
    pub(super) entities: Vec<Entity>,
    pub(super) next_id: u64,
}

impl Daemon {
    /// Everything as it stands, and every change from this moment on.
    ///
    /// **Both under one lock**, which is the whole point: a snapshot taken
    /// before subscribing misses whatever happened in between, and one taken
    /// after shows a change the subscriber is about to be told about again.
    pub fn subscribe(&self) -> (Vec<Entity>, broadcast::Receiver<Event>) {
        let world = self.world.lock().expect("world lock");
        (world.entities.clone(), self.deltas.subscribe())
    }

    /// Everything the world holds, for whoever needs to look something up.
    pub(crate) fn with_world<T>(&self, look: impl FnOnce(&[Entity]) -> T) -> T {
        let world = self.world.lock().expect("world lock");
        look(&world.entities)
    }

    /// Tell every subscriber something happened.
    ///
    /// A door rather than a wider field, and the difference is
    /// [`broadcast::Sender::subscribe`]: widening `deltas` would hand the whole
    /// crate a way to join the broadcast without the world lock, which is the
    /// one thing the invariant at the top of this file forbids. Sending has no
    /// such hazard, so sending is what is offered.
    ///
    /// Failure is ignored, as it is everywhere else here: no subscriber is the
    /// ordinary state of a daemon nobody has connected to yet.
    pub(crate) fn announce(&self, event: Event) {
        let _ = self.deltas.send(event);
    }

    /// Say a session is in a new state. Broadcast only when it really changed,
    /// so a client is woken by news rather than by repetition.
    pub(crate) fn set_status(&self, id: EntityId, status: &str) {
        let cleared = {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return;
            };
            if row.status == status {
                return;
            }
            row.status = status.to_string();
            // Working again is the end of waiting: the mark said "nothing is
            // happening here", and that stopped being true.
            let cleared = status == wf_core::status::RUNNING && row.waiting;
            if cleared {
                row.waiting = false;
            }
            let row = Entity::Session(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
            cleared
        };
        if cleared {
            self.remember_waiting(id, false);
        }
    }

    /// The conversation a session row stands for: the one this daemon launched
    /// for it, or the one it found on disk. None for anything that is not a
    /// conversation.
    fn conversation_of(&self, id: EntityId) -> Option<String> {
        let launched = self
            .agents
            .lock()
            .expect("agents lock")
            .get(&id)
            .map(|a| a.uuid.clone());
        launched.or_else(|| self.past_of(id).map(|p| p.uuid))
    }

    /// Write the mark down against the conversation, so it outlives the daemon.
    /// Nothing is written when it already says that.
    fn remember_waiting(&self, id: EntityId, on: bool) {
        let Some(uuid) = self.conversation_of(id) else {
            return;
        };
        let changed = {
            let mut set = self.waiting.lock().expect("waiting lock");
            if on {
                set.insert(uuid)
            } else {
                set.remove(&uuid)
            }
        };
        if changed {
            self.persist();
        }
    }

    /// A conversation that has gone, with the mark it carried.
    pub(crate) fn forget_waiting(&self, uuid: &str) {
        if self.waiting.lock().expect("waiting lock").remove(uuid) {
            self.persist();
        }
    }

    /// Mark a session as waiting on something outside the app, or clear it.
    /// Kept on the row, so a client that reconnects hears it with the
    /// snapshot, and written down against the conversation, so it is still
    /// there after a restart. False for a row that is not a session.
    pub fn set_waiting(&self, id: EntityId, on: bool) -> bool {
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return false;
            };
            if row.waiting != on {
                row.waiting = on;
                let row = Entity::Session(row.clone());
                let _ = self.deltas.send(Event::Upserted(row));
            }
        }
        self.remember_waiting(id, on);
        true
    }

    /// Bring a conversation's row up to date with what is on disk: what it is
    /// called, whether anything has it open, and when it last moved. Broadcast
    /// only when one of the three really differs, which is nearly every sweep's
    /// answer for nearly every row.
    pub(crate) fn touch_session(&self, id: EntityId, name: &str, status: &str, updated: u64) {
        let mut world = self.world.lock().expect("world lock");
        let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id) else {
            return;
        };
        if row.name == name && row.status == status && row.updated == updated {
            return;
        }
        row.name = name.to_string();
        row.status = status.to_string();
        row.updated = updated;
        let row = Entity::Session(row.clone());
        let _ = self.deltas.send(Event::Upserted(row));
    }

    /// Change what a session's row is called, broadcast only if it differs.
    pub(crate) fn rename_session(&self, id: EntityId, name: &str) {
        let mut world = self.world.lock().expect("world lock");
        let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id) else {
            return;
        };
        if row.name == name {
            return;
        }
        row.name = name.to_string();
        let row = Entity::Session(row.clone());
        let _ = self.deltas.send(Event::Upserted(row));
    }

    /// Say which account a project belongs to, and whether that was somebody's
    /// choice. Written down when it changes: a choice must survive a restart,
    /// and a reading of the file is cheap to take again but saves the first
    /// look at it being wrong.
    pub(crate) fn set_account(&self, id: EntityId, account: &str, pinned: bool) -> bool {
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Project(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return false;
            };
            if row.account == account && row.pinned == pinned {
                return true;
            }
            row.account = account.to_string();
            row.pinned = pinned;
            let row = Entity::Project(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
        }
        self.persist();
        true
    }

    /// Turn isolated checkouts on or off for a project. Written down: it is a
    /// choice somebody made, not something the next daemon can work out.
    pub(crate) fn set_isolated(&self, id: EntityId, on: bool) -> bool {
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Project(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return false;
            };
            if row.isolated == on {
                return true;
            }
            row.isolated = on;
            let row = Entity::Project(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
        }
        self.persist();
        true
    }

    /// Move a project below the second line, or back above it. Written down
    /// for the same reason as the order: it is a choice somebody made.
    pub fn set_later(&self, id: EntityId, on: bool) -> bool {
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Project(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return false;
            };
            if row.later == on {
                return true;
            }
            row.later = on;
            let row = Entity::Project(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
        }
        self.persist();
        true
    }

    /// Mark a project as top priority, or take the mark off. Written down: it
    /// is a choice somebody made.
    pub fn set_priority(&self, id: EntityId, on: bool) -> bool {
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Project(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return false;
            };
            if row.priority == on {
                return true;
            }
            row.priority = on;
            let row = Entity::Project(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
        }
        self.persist();
        true
    }

    /// Put the projects in this order, and keep it. Only the projects' places
    /// among themselves change: whatever sits between them in the list stays
    /// where it is. One a client left out follows the ones it named, in the
    /// order it already had; one it named that is not there is ignored.
    ///
    /// Written down, because the order is a choice somebody made — and said to
    /// everyone, because nothing else about a project's row changes when it
    /// moves.
    pub fn order_projects(&self, order: &[EntityId]) {
        {
            let mut world = self.world.lock().expect("world lock");
            let slots: Vec<usize> = world
                .entities
                .iter()
                .enumerate()
                .filter(|(_, e)| matches!(e, Entity::Project(_)))
                .map(|(i, _)| i)
                .collect();
            let have: Vec<Entity> = slots.iter().map(|&i| world.entities[i].clone()).collect();
            let mut next: Vec<Entity> = Vec::with_capacity(have.len());
            for id in order {
                if let Some(e) = have.iter().find(|e| e.id() == *id) {
                    if !next.iter().any(|n| n.id() == *id) {
                        next.push(e.clone());
                    }
                }
            }
            for e in &have {
                if !next.iter().any(|n| n.id() == e.id()) {
                    next.push(e.clone());
                }
            }
            if next == have {
                return;
            }
            let projects: Vec<EntityId> = next.iter().map(Entity::id).collect();
            for (slot, entity) in slots.into_iter().zip(next) {
                world.entities[slot] = entity;
            }
            let _ = self.deltas.send(Event::Ordered { projects });
        }
        self.persist();
    }

    /// Say what a checkout is called now, because a branch was renamed under
    /// it (L2 M2.4). Written down, so a rename seen once does not have to be
    /// seen again after a restart.
    ///
    /// **A name we are not sure of never replaces one we have.** Git reports a
    /// checkout that is on no branch as a bare commit id, which is what every
    /// rebase and every history rewrite passes through; a row that turned into
    /// eight hex digits and back again each time an agent tidied its history
    /// would be worse than a row that lags. So `sure` false is a no-op, and the
    /// row goes on showing the last real name there was.
    pub(crate) fn rename_worktree(&self, id: EntityId, name: &str, sure: bool) {
        if !sure || name.trim().is_empty() {
            return;
        }
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Worktree(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return;
            };
            if row.name == name {
                return;
            }
            row.name = name.to_string();
            let row = Entity::Worktree(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
        }
        self.persist();
    }

    /// Record what freedoms a session was launched with (T13).
    ///
    /// Set once, just after the launch, because the row exists before the argv
    /// does and this is read back out of the argv — what the CLI was actually
    /// told, rather than what we meant to tell it. A launch that said nothing
    /// about permissions leaves the row saying nothing about them.
    pub(crate) fn note_freedoms(&self, id: EntityId, mode: Option<String>) {
        if mode.is_none() {
            return;
        }
        let mut world = self.world.lock().expect("world lock");
        let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id) else {
            return;
        };
        if row.permission_mode == mode {
            return;
        }
        row.permission_mode = mode;
        let row = Entity::Session(row.clone());
        let _ = self.deltas.send(Event::Upserted(row));
    }

    /// Say where a project's folder is now, what it is called there, and where
    /// its checkouts are. Written down: the next daemon has nothing else to
    /// find the folder by.
    ///
    /// One pass under the lock, so no client ever sees the project at its new
    /// path with a checkout still at the old one.
    pub(crate) fn rehome(
        &self,
        project: EntityId,
        path: &str,
        name: &str,
        checkouts: &[(EntityId, String)],
    ) {
        {
            let mut world = self.world.lock().expect("world lock");
            for entity in world.entities.iter_mut() {
                match entity {
                    Entity::Project(row) if row.id == project => {
                        row.path = path.to_string();
                        row.name = name.to_string();
                    }
                    Entity::Worktree(row) => match checkouts.iter().find(|(id, _)| *id == row.id) {
                        Some((_, to)) => row.path = to.clone(),
                        None => continue,
                    },
                    _ => continue,
                }
                let _ = self.deltas.send(Event::Upserted(entity.clone()));
            }
        }
        self.persist();
    }

    /// Record which model a session is on: at launch, what it asked for; after
    /// that, whatever wrote its latest reply. Nothing known is not news — a
    /// transcript with no reply yet leaves the launch's answer standing.
    pub(crate) fn note_model(&self, id: EntityId, model: Option<String>) {
        if model.is_none() {
            return;
        }
        let mut world = self.world.lock().expect("world lock");
        let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id) else {
            return;
        };
        if row.model == model {
            return;
        }
        row.model = model;
        let row = Entity::Session(row.clone());
        let _ = self.deltas.send(Event::Upserted(row));
    }

    pub(crate) fn insert_entity(&self, make: impl FnOnce(EntityId) -> Entity) -> EntityId {
        self.insert(make)
    }

    /// A worktree row for one that already exists on disk. Adoption, and the
    /// only way a row is made that we are not allowed to remove later.
    pub fn insert_worktree(&self, make: impl FnOnce(EntityId) -> Entity) -> EntityId {
        self.insert(make)
    }

    pub(crate) fn remove_entity(&self, id: EntityId) {
        self.remove(id);
    }

    /// Anything new, persisted half or not.
    ///
    /// A session is not written down — its process is not coming back — but the
    /// id it took is, because a client holds ids on its folds and its selection
    /// and a restarted daemon that handed the same one out again would move
    /// someone's cursor onto a row they never chose.
    pub(crate) fn insert(&self, make: impl FnOnce(EntityId) -> Entity) -> EntityId {
        let id = {
            let mut world = self.world.lock().expect("world lock");
            world.next_id += 1;
            let entity = make(EntityId(world.next_id));
            let id = entity.id();
            world.entities.push(entity.clone());
            let _ = self.deltas.send(Event::Upserted(entity));
            id
        };
        self.persist();
        id
    }

    pub(crate) fn remove(&self, id: EntityId) {
        self.recipes.lock().expect("recipes lock").remove(&id);
        self.past.lock().expect("past lock").remove(&id);
        let keep = {
            let mut world = self.world.lock().expect("world lock");
            let keep = world
                .entities
                .iter()
                .find(|e| e.id() == id)
                .is_some_and(outlives_us);
            world.entities.retain(|e| e.id() != id);
            let _ = self.deltas.send(Event::Removed(id));
            keep
        };
        if keep {
            self.persist();
        }
    }

    /// Write the world's persisted half out.
    ///
    /// The snapshot is taken **after** the saving lock is held, never before:
    /// two changes at once then write in the order they took their snapshots,
    /// and the file cannot end up describing the older of the two.
    pub(crate) fn persist(&self) {
        let _ordered = self.saving.lock().expect("saving lock");
        let saved = {
            let world = self.world.lock().expect("world lock");
            Saved::of(world.next_id, &world.entities)
        };
        let mut saved = saved;
        saved.waiting = self
            .waiting
            .lock()
            .expect("waiting lock")
            .iter()
            .cloned()
            .collect();
        saved.waiting.sort();
        self.store.save(&saved);
    }
}

/// Whether this is one of the things the next daemon should find. Projects and
/// the checkouts under them are; sessions are not, because their processes go
/// when the daemon does.
fn outlives_us(entity: &Entity) -> bool {
    matches!(entity, Entity::Project(_) | Entity::Worktree(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::Daemon;
    use std::sync::Arc;
    use wf_core::proto::Session;
    use wf_core::status;

    fn with_session(daemon: &Arc<Daemon>) -> EntityId {
        daemon.insert_entity(|id| {
            Entity::Session(Session {
                id,
                parent: EntityId(0),
                name: "s".into(),
                status: status::FINISHED_UNREAD.into(),
                permission_mode: None,
                model: None,
                updated: 0,
                waiting: false,
            })
        })
    }

    fn waiting(daemon: &Arc<Daemon>, id: EntityId) -> bool {
        daemon.with_world(|rows| {
            rows.iter()
                .any(|e| matches!(e, Entity::Session(s) if s.id == id && s.waiting))
        })
    }

    #[test]
    fn the_mark_is_kept_until_the_session_starts_working_again() {
        let daemon = Daemon::new();
        let id = with_session(&daemon);
        assert!(daemon.set_waiting(id, true));
        assert!(waiting(&daemon, id));

        // Other news does not take it off; working again does.
        daemon.set_status(id, status::FINISHED);
        assert!(waiting(&daemon, id));
        daemon.set_status(id, status::RUNNING);
        assert!(!waiting(&daemon, id));
    }

    /// A daemon on a store in its own folder, with one saved conversation.
    fn conversation(store: &std::sync::Arc<crate::store::Json>) -> (Arc<Daemon>, EntityId) {
        let daemon = Daemon::with_store(store.clone());
        let id = with_session(&daemon);
        daemon.past.lock().unwrap().insert(
            id,
            crate::conversations::Past {
                uuid: "abc-123".into(),
                harness: wf_agent::harness::CLAUDE_CODE,
            },
        );
        (daemon, id)
    }

    fn store(name: &str) -> std::sync::Arc<crate::store::Json> {
        let dir = std::env::temp_dir().join(format!("wf-waiting-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::sync::Arc::new(crate::store::Json::at(dir.join("state.json")))
    }

    #[test]
    fn the_mark_on_a_conversation_survives_a_restart() {
        let store = store("survives");
        let (daemon, id) = conversation(&store);
        daemon.set_waiting(id, true);

        let next = Daemon::with_store(store.clone());
        assert!(next.waiting.lock().unwrap().contains("abc-123"));
    }

    #[test]
    fn taking_the_mark_off_survives_a_restart_too() {
        let store = store("off");
        let (daemon, id) = conversation(&store);
        daemon.set_waiting(id, true);
        daemon.set_waiting(id, false);

        let next = Daemon::with_store(store.clone());
        assert!(next.waiting.lock().unwrap().is_empty());
    }

    #[test]
    fn working_again_takes_the_kept_mark_off() {
        let store = store("working");
        let (daemon, id) = conversation(&store);
        daemon.set_waiting(id, true);
        daemon.set_status(id, status::RUNNING);

        let next = Daemon::with_store(store.clone());
        assert!(next.waiting.lock().unwrap().is_empty());
    }

    #[test]
    fn a_conversation_that_goes_takes_its_mark_with_it() {
        let store = store("gone");
        let (daemon, id) = conversation(&store);
        daemon.set_waiting(id, true);
        daemon.forget_waiting("abc-123");

        let next = Daemon::with_store(store.clone());
        assert!(next.waiting.lock().unwrap().is_empty());
    }

    #[test]
    fn marking_something_that_is_not_a_session_says_so() {
        let daemon = Daemon::new();
        assert!(!daemon.set_waiting(EntityId(404), true));
    }
}
