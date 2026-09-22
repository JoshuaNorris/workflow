//! The world: the entities a client sees, the sessions behind them, and the
//! stream of changes to both.
//!
//! Every change is made and broadcast under the one lock, and a subscriber
//! takes its snapshot and joins the broadcast under that same lock — so a
//! client can neither miss a change nor see one twice.

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, Weak};

use tokio::sync::broadcast;

use wf_core::proto::{Entity, EntityId, Event, Project, Session as SessionRow};

use crate::session::Session;
use crate::shell::Shell;

/// How many changes a slow client may fall behind before it is sent a fresh
/// snapshot instead. Changes are rare — a session starting or ending — so this
/// is never reached by anything but a client that has stopped reading.
const BACKLOG: usize = 256;

/// Where a status id comes from is Layer 4's table; these two are the only
/// facts the daemon itself knows about a plain shell.
pub const ALIVE: &str = "fresh";
pub const EXITED: &str = "terminated";

/// What a session is opened at before any client has said how big its pane
/// is. The first attach resizes it.
pub const OPENING_SIZE: (u16, u16) = (80, 24);

pub struct Daemon {
    world: Mutex<World>,
    sessions: Mutex<HashMap<EntityId, Arc<Session>>>,
    deltas: broadcast::Sender<Event>,
}

#[derive(Default)]
struct World {
    entities: Vec<Entity>,
    next_id: u64,
}

impl Daemon {
    pub fn new() -> Arc<Daemon> {
        Arc::new(Daemon {
            world: Mutex::new(World::default()),
            sessions: Mutex::new(HashMap::new()),
            deltas: broadcast::Sender::new(BACKLOG),
        })
    }

    /// A project for a directory, named after its last component.
    pub fn add_project(&self, path: &Path) -> EntityId {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        self.insert(|id| {
            Entity::Project(Project {
                id,
                name,
                path: path.display().to_string(),
            })
        })
    }

    /// Start `shell` in `cwd` as a session under `parent`.
    pub fn start_session(
        self: &Arc<Self>,
        parent: EntityId,
        shell: &Shell,
        cwd: &Path,
    ) -> io::Result<EntityId> {
        let name = shell.name();
        let id = self.insert(|id| {
            Entity::Session(SessionRow {
                id,
                parent,
                name,
                status: ALIVE.to_string(),
            })
        });
        let daemon: Weak<Daemon> = Arc::downgrade(self);
        let spawned = Session::spawn(id, shell, cwd, OPENING_SIZE, move |code| {
            if let Some(daemon) = daemon.upgrade() {
                daemon.exited(id, code);
            }
        });
        match spawned {
            Ok(session) => {
                self.sessions
                    .lock()
                    .expect("sessions lock")
                    .insert(id, session);
                Ok(id)
            }
            Err(e) => {
                self.remove(id);
                Err(e)
            }
        }
    }

    /// Everything as it stands, and every change from this moment on.
    pub fn subscribe(&self) -> (Vec<Entity>, broadcast::Receiver<Event>) {
        let world = self.world.lock().expect("world lock");
        (world.entities.clone(), self.deltas.subscribe())
    }

    pub fn session(&self, id: EntityId) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .expect("sessions lock")
            .get(&id)
            .cloned()
    }

    /// End every session. Their children go with them.
    pub fn shutdown(&self) {
        self.sessions.lock().expect("sessions lock").clear();
    }

    fn exited(&self, id: EntityId, code: Option<i32>) {
        let mut world = self.world.lock().expect("world lock");
        let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id) else {
            return;
        };
        row.status = EXITED.to_string();
        let row = Entity::Session(row.clone());
        // No subscribers is not an error: nobody is watching.
        let _ = self.deltas.send(Event::Upserted(row));
        let _ = self.deltas.send(Event::Exited { session: id, code });
    }

    fn insert(&self, make: impl FnOnce(EntityId) -> Entity) -> EntityId {
        let mut world = self.world.lock().expect("world lock");
        world.next_id += 1;
        let entity = make(EntityId(world.next_id));
        let id = entity.id();
        world.entities.push(entity.clone());
        let _ = self.deltas.send(Event::Upserted(entity));
        id
    }

    fn remove(&self, id: EntityId) {
        let mut world = self.world.lock().expect("world lock");
        world.entities.retain(|e| e.id() != id);
        let _ = self.deltas.send(Event::Removed(id));
    }
}
