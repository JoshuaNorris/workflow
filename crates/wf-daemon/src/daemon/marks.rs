//! The marks a person puts on a project: its account, whether it gets
//! checkouts of its own, whether it is for later or archived, whether it is top
//! priority, and whether somebody is working on it in another app.
//!
//! Split out of `world.rs` when that file reached the 500-line limit (Rule 3).
//! The seam is the honest one: each of these is one flag on a project's row,
//! changed under the world lock, broadcast, and written down because it is a
//! choice somebody made.

use wf_core::proto::{Entity, EntityId, Event};

use crate::daemon::Daemon;

impl Daemon {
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

    /// Put a project in the archive folder, or take it out. Only the mark: what
    /// archiving does to the project's conversations is
    /// [`Daemon::archive_project`]'s. Written down: it is a choice somebody
    /// made.
    pub fn set_archived(&self, id: EntityId, on: bool) -> bool {
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Project(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return false;
            };
            if row.archived == on {
                return true;
            }
            row.archived = on;
            let row = Entity::Project(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
        }
        self.persist();
        true
    }

    /// Say where a project's code lives online (M3.27). Not a mark anybody
    /// puts on it — git says — but kept on the row the same way and written
    /// down with the rest, so a restart has it before git is asked again.
    pub(crate) fn set_home(&self, id: EntityId, home: &str) {
        {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Project(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return;
            };
            if row.home == home {
                return;
            }
            row.home = home.to_string();
            let row = Entity::Project(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
        }
        self.persist();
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

    /// Say somebody is working on a project in another app, from `at`
    /// (milliseconds), or that they stopped then. Not written down with the
    /// rest — a restart ends it — but told to the record of working time,
    /// which is the whole point of it. False for a project nobody has.
    pub fn set_elsewhere(&self, id: EntityId, on: bool, at: u64) -> bool {
        let who = {
            let mut world = self.world.lock().expect("world lock");
            let Some(Entity::Project(row)) = world.entities.iter_mut().find(|e| e.id() == id)
            else {
                return false;
            };
            if (row.elsewhere != 0) == on {
                return true;
            }
            row.elsewhere = if on { at / 1000 } else { 0 };
            let row = Entity::Project(row.clone());
            let _ = self.deltas.send(Event::Upserted(row));
            self.who_of_project(&world.entities, id, None)
        };
        if let Some(who) = who {
            self.note_away(who, on, at);
        }
        true
    }
}
