//! The world: the entities a client sees, the sessions behind them, and the
//! stream of changes to both.
//!
//! Every change is made and broadcast under the one lock, and a subscriber
//! takes its snapshot and joins the broadcast under that same lock — so a
//! client can neither miss a change nor see one twice.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use tokio::sync::broadcast;

use wf_agent::hooks::HookServer;
use wf_core::proto::{Entity, EntityId, Event, Project, Session as SessionRow};
use wf_core::status;

use crate::agent::Agent;
use crate::session::{Session, SessionEvent, Spawn};

/// Where per-session files go unless a daemon is told otherwise.
fn default_state_dir() -> PathBuf {
    std::env::var_os("WORKFLOW_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("workflow-agents")
}

/// How many changes a slow client may fall behind before it is sent a fresh
/// snapshot instead. Changes are rare — a session starting or ending — so this
/// is never reached by anything but a client that has stopped reading.
const BACKLOG: usize = 256;

/// What a session is worth saying about it before Layer 4 has heard anything.
/// The spellings are shared (`wf_core::status`); what they *mean* is the
/// harness's table, and the daemon still never looks inside one.
pub const ALIVE: &str = status::FRESH;
pub const EXITED: &str = status::TERMINATED;

/// What a session is opened at before any client has said how big its pane
/// is. The first attach resizes it.
pub const OPENING_SIZE: (u16, u16) = (80, 24);

pub struct Daemon {
    world: Mutex<World>,
    sessions: Mutex<HashMap<EntityId, Arc<Session>>>,
    deltas: broadcast::Sender<Event>,
    /// The supervised sessions, by the same id their row has — which is also
    /// the id in their hook URL, so nothing has to be correlated.
    pub(crate) agents: Mutex<HashMap<EntityId, Agent>>,
    /// Set once, by whoever bound the port. Without it an agent still launches;
    /// it just has no way to say what it is doing.
    pub(crate) hooks: OnceLock<Arc<HookServer>>,
    /// Where per-session files go. A field rather than a constant so that two
    /// daemons in one process — which is what the tests are — cannot write over
    /// each other's.
    state: Mutex<PathBuf>,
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
            agents: Mutex::new(HashMap::new()),
            hooks: OnceLock::new(),
            state: Mutex::new(default_state_dir()),
        })
    }

    /// Where per-session files live — the settings file each agent is launched
    /// with, and nothing a person is meant to read. Ours alone, and never a
    /// directory Claude Code owns.
    pub fn state_dir(&self) -> PathBuf {
        self.state.lock().expect("state dir").clone()
    }

    /// Put them somewhere else. For a second daemon in the same process.
    pub fn with_state_dir(&self, dir: PathBuf) {
        *self.state.lock().expect("state dir") = dir;
    }

    /// Serve hook callbacks on this listener. Called once, at startup.
    pub fn with_hooks(&self, server: Arc<HookServer>) {
        let _ = self.hooks.set(server);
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

    /// Start `what` as a session called `name` under `parent`.
    pub fn start_session(
        self: &Arc<Self>,
        parent: EntityId,
        name: &str,
        what: &Spawn,
    ) -> io::Result<EntityId> {
        self.start_session_with(parent, name, |_| Ok(what.clone()))
    }

    /// The same, for a session that cannot be spelled until it has an id.
    ///
    /// An agent is exactly that: its hook URL carries its own row's id, so the
    /// row has to exist before the argv does. The row is taken away again if
    /// `make` fails, so a launch that never happened leaves nothing behind.
    pub fn start_session_with(
        self: &Arc<Self>,
        parent: EntityId,
        name: &str,
        make: impl FnOnce(EntityId) -> io::Result<Spawn>,
    ) -> io::Result<EntityId> {
        let name = name.to_string();
        let id = self.insert(|id| {
            Entity::Session(SessionRow {
                id,
                parent,
                name,
                status: ALIVE.to_string(),
            })
        });
        let what = match make(id) {
            Ok(what) => what,
            Err(e) => {
                self.remove(id);
                return Err(e);
            }
        };
        let daemon: Weak<Daemon> = Arc::downgrade(self);
        let spawned = Session::spawn(id, &what, OPENING_SIZE, move |event| {
            let Some(daemon) = daemon.upgrade() else {
                return;
            };
            match event {
                SessionEvent::Exited(code) => daemon.exited(id, code),
                SessionEvent::Progress(busy) => daemon.progress(id, busy),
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

    /// End every session. Their children go with them, and so do the files
    /// they were launched with — a daemon stopping should leave nothing of ours
    /// behind, and the exit callbacks that would have tidied up do not reliably
    /// run before the process is gone.
    pub fn shutdown(&self) {
        let ours: Vec<EntityId> = self
            .sessions
            .lock()
            .expect("sessions lock")
            .keys()
            .copied()
            .collect();
        for id in ours {
            self.retire_agent(id);
        }
        let sessions: Vec<Arc<Session>> = self
            .sessions
            .lock()
            .expect("sessions lock")
            .drain()
            .map(|(_, session)| session)
            .collect();
        for session in sessions {
            session.kill();
        }
    }

    /// End one session, and stop listening for anything it might still say.
    pub(crate) fn end_session(&self, id: EntityId) {
        let session = self.sessions.lock().expect("sessions lock").remove(&id);
        // Killed rather than merely dropped: an attached client holds a
        // reference of its own, and waiting for it to notice is waiting.
        if let Some(session) = session {
            session.kill();
        }
        self.forget_agent(id);
        self.remove(id);
    }

    /// Everything the world holds, for whoever needs to look something up.
    pub(crate) fn with_world<T>(&self, look: impl FnOnce(&[Entity]) -> T) -> T {
        let world = self.world.lock().expect("world lock");
        look(&world.entities)
    }

    /// Say a session is in a new state. Broadcast only when it really changed,
    /// so a client is woken by news rather than by repetition.
    pub(crate) fn set_status(&self, id: EntityId, status: &str) {
        let mut world = self.world.lock().expect("world lock");
        let Some(Entity::Session(row)) = world.entities.iter_mut().find(|e| e.id() == id) else {
            return;
        };
        if row.status == status {
            return;
        }
        row.status = status.to_string();
        let row = Entity::Session(row.clone());
        let _ = self.deltas.send(Event::Upserted(row));
    }

    fn exited(&self, id: EntityId, code: Option<i32>) {
        // **Tell the machine first.** Everything else that can move a row —
        // a hook still in the queue, a progress byte still in the pipe, someone
        // attaching to read the last screen, the timer coming round — is
        // refused once it knows, and every one of those would otherwise repaint
        // a dead session as working, finished or read.
        if let Some(agent) = self.agents.lock().expect("agents lock").get_mut(&id) {
            agent.machine.exited();
        }
        // The row stays — its last screen is worth reading — and so does what
        // we know about it, because the conversation can still be picked up
        // again. What goes is the hook channel: the file it was launched with,
        // and the token that would have let anything report on it.
        self.retire_agent(id);
        self.set_status(id, EXITED);
        let _ = self.deltas.send(Event::Exited { session: id, code });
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
