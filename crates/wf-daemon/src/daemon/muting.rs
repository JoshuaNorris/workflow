//! Muting: a project, or one conversation, that makes no sound.
//!
//! The app plays no sound itself. The ring when a session finishes or asks for
//! something is a Claude Code hook outside this repo, which reads the saved
//! file to decide whether to play anything. So the whole of muting, here, is
//! keeping the mark on the row so the list can show it, and writing it down
//! where that hook looks: on the project's row for a project, and against the
//! conversation's id for a session — the id the hook is handed.
//!
//! Unlike the waiting mark, nothing takes a mute off by itself. It is a choice
//! about how loud something is, not news about what it is doing.

use wf_core::proto::{Entity, EntityId, Event};

use crate::daemon::Daemon;

impl Daemon {
    /// Mute a project or a session, or unmute it, whichever `target` is.
    /// False for anything else.
    pub fn set_muted(&self, target: EntityId, on: bool) -> bool {
        let session = {
            let mut world = self.world.lock().expect("world lock");
            let (changed, session) = match world.entities.iter_mut().find(|e| e.id() == target) {
                Some(Entity::Project(row)) => {
                    let changed = row.muted != on;
                    row.muted = on;
                    (changed, false)
                }
                Some(Entity::Session(row)) => {
                    let changed = row.muted != on;
                    row.muted = on;
                    (changed, true)
                }
                _ => return false,
            };
            if changed {
                let row = world
                    .entities
                    .iter()
                    .find(|e| e.id() == target)
                    .cloned()
                    .expect("the row just changed");
                let _ = self.deltas.send(Event::Upserted(row));
            }
            session
        };
        if session {
            self.remember_muted(target, on);
        } else {
            self.persist();
        }
        true
    }

    /// Write a session's mute down against its conversation. Nothing is
    /// written when it already says that.
    fn remember_muted(&self, id: EntityId, on: bool) {
        let Some(uuid) = self.conversation_of(id) else {
            return;
        };
        let changed = {
            let mut set = self.muted.lock().expect("muted lock");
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

    /// Whether this conversation was muted, for a row that is about to stand
    /// for it.
    pub(crate) fn is_muted(&self, uuid: &str) -> bool {
        self.muted.lock().expect("muted lock").contains(uuid)
    }

    /// Put a conversation's mute back on the row now standing for it: a
    /// session that picked a muted conversation up again stays quiet, and
    /// says so.
    pub(crate) fn note_muted(&self, id: EntityId) {
        let Some(uuid) = self.conversation_of(id) else {
            return;
        };
        if !self.is_muted(&uuid) {
            return;
        }
        let mut world = self.world.lock().expect("world lock");
        let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id) else {
            return;
        };
        if row.muted {
            return;
        }
        row.muted = true;
        let row = Entity::Session(row.clone());
        let _ = self.deltas.send(Event::Upserted(row));
    }

    /// A conversation that has gone, with the mute it carried.
    pub(crate) fn forget_muted(&self, uuid: &str) {
        if self.muted.lock().expect("muted lock").remove(uuid) {
            self.persist();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use wf_core::proto::{Entity, EntityId, Session};
    use wf_core::status;

    use crate::daemon::Daemon;

    fn with_session(daemon: &Arc<Daemon>) -> EntityId {
        daemon.insert_entity(|id| {
            Entity::Session(Session {
                id,
                parent: EntityId(0),
                name: "s".into(),
                status: status::FINISHED.into(),
                permission_mode: None,
                model: None,
                updated: 0,
                waiting: false,
                muted: false,
            })
        })
    }

    fn muted(daemon: &Arc<Daemon>, id: EntityId) -> bool {
        daemon.with_world(|rows| {
            rows.iter().any(|e| match e {
                Entity::Session(s) => s.id == id && s.muted,
                Entity::Project(p) => p.id == id && p.muted,
                Entity::Worktree(_) => false,
            })
        })
    }

    fn store(name: &str) -> Arc<crate::store::Json> {
        let dir = std::env::temp_dir().join(format!("wf-muted-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Arc::new(crate::store::Json::at(dir.join("state.json")))
    }

    /// A daemon on a store of its own, with one saved conversation.
    fn conversation(store: &Arc<crate::store::Json>) -> (Arc<Daemon>, EntityId) {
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

    #[test]
    fn a_muted_session_stays_muted_whatever_it_does() {
        let daemon = Daemon::new();
        let id = with_session(&daemon);
        assert!(daemon.set_muted(id, true));
        daemon.set_status(id, status::RUNNING);
        daemon.set_status(id, status::FINISHED_UNREAD);
        assert!(muted(&daemon, id));
        assert!(daemon.set_muted(id, false));
        assert!(!muted(&daemon, id));
    }

    #[test]
    fn a_muted_conversation_is_written_down_where_the_sound_hook_looks() {
        let store = store("written");
        let (daemon, id) = conversation(&store);
        daemon.set_muted(id, true);

        let next = Daemon::with_store(store.clone());
        assert!(next.is_muted("abc-123"));
        let on_disk = std::fs::read_to_string(store.path()).unwrap();
        assert!(on_disk.contains("\"muted\""), "{on_disk}");
    }

    #[test]
    fn unmuting_a_conversation_survives_a_restart_too() {
        let store = store("unmuted");
        let (daemon, id) = conversation(&store);
        daemon.set_muted(id, true);
        daemon.set_muted(id, false);

        let next = Daemon::with_store(store.clone());
        assert!(!next.is_muted("abc-123"));
    }

    #[test]
    fn a_conversation_that_goes_takes_its_mute_with_it() {
        let store = store("gone");
        let (daemon, id) = conversation(&store);
        daemon.set_muted(id, true);
        daemon.forget_muted("abc-123");

        let next = Daemon::with_store(store.clone());
        assert!(!next.is_muted("abc-123"));
    }

    #[test]
    fn a_row_picking_a_muted_conversation_up_is_muted_too() {
        let store = store("picked-up");
        let (daemon, id) = conversation(&store);
        daemon.set_muted(id, true);

        let again = with_session(&daemon);
        daemon.past.lock().unwrap().insert(
            again,
            crate::conversations::Past {
                uuid: "abc-123".into(),
                harness: wf_agent::harness::CLAUDE_CODE,
            },
        );
        daemon.note_muted(again);
        assert!(muted(&daemon, again));
    }

    #[test]
    fn muting_something_that_is_neither_says_so() {
        let daemon = Daemon::new();
        assert!(!daemon.set_muted(EntityId(404), true));
    }
}
