//! The world: the entities a client sees, the sessions behind them, and the
//! stream of changes to both.
//!
//! Every change is made and broadcast under the one lock, and a subscriber
//! takes its snapshot and joins the broadcast under that same lock — so a
//! client can neither miss a change nor see one twice.
//!
//! The half of it that outlives the process — projects and the checkouts under
//! them — goes to a [`Store`](crate::store::Store) as it changes. Sessions do
//! not: they die with the daemon that started them.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use tokio::sync::broadcast;

use wf_agent::hooks::HookServer;
use wf_core::proto::{Entity, EntityId, Event, Session as SessionRow};
use wf_core::status;

use crate::agent::Agent;
use crate::session::{Session, SessionEvent, Spawn};
use crate::store::{Nowhere, Saved, Store};

/// Where per-session files go unless a daemon is told otherwise: beside the
/// saved tree, under this instance's own directory. Ours alone, and never a
/// directory Claude Code owns (L4 D4).
fn default_state_dir() -> PathBuf {
    wf_core::dirs::instance_dir().join("agents")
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
    pub(crate) sessions: Mutex<HashMap<EntityId, Arc<Session>>>,
    deltas: broadcast::Sender<Event>,
    /// The supervised sessions, by the same id their row has — which is also
    /// the id in their hook URL, so nothing has to be correlated.
    ///
    /// Two rules, both written up on [`Daemon::tick`], which is the code that
    /// obeys them and reads as over-careful until you know why.
    ///
    /// **Never held across a look into [`Daemon::sessions`]**, directly or
    /// through [`Daemon::session`]: the one nesting in this tree runs the
    /// other way and a reverse would deadlock with no timeout (T23). And **an
    /// agent may exist before its session does**, so anything walking this map
    /// must tolerate a `None` from `session`.
    pub(crate) agents: Mutex<HashMap<EntityId, Agent>>,
    /// Set once, by whoever bound the port. Without it an agent still launches;
    /// it just has no way to say what it is doing.
    pub(crate) hooks: OnceLock<Arc<HookServer>>,
    /// Where per-session files go. A field rather than a constant so that two
    /// daemons in one process — which is what the tests are — cannot write over
    /// each other's.
    state: Mutex<PathBuf>,
    /// How long a session's screen may show nothing before its row stops
    /// claiming it is working (T18). A value rather than a constant so a test
    /// about it takes a moment rather than a minute.
    silence: Mutex<Duration>,
    /// What the next daemon will find. Written as it changes.
    store: Arc<dyn Store>,
    /// Held across "take a snapshot, write it out", so that two changes at once
    /// cannot write their snapshots in the wrong order and leave the file
    /// describing the older of the two.
    saving: Mutex<()>,
    /// Held across "has this session ended? then start it again", so two
    /// clients pressing at once produce one session rather than two. The
    /// check and the spawn are one operation or they are a race.
    spawning: Mutex<()>,
    /// What each session was started with, kept so it can be started again
    /// after it has ended. Taken rather than copied when it is used, so the
    /// old row stops owning the recipe the moment a new row has it — the same
    /// shape as an agent's conversation moving to the session that resumed it.
    recipes: Mutex<HashMap<EntityId, Spawn>>,
    /// Held across "change a checkout on disk, then change its row".
    ///
    /// Git's answer and the rows are two records of one thing, and between
    /// cutting a worktree and giving it a row there is a moment when git knows
    /// about a checkout that has none. The reconcile would adopt it — a second
    /// row for the same directory, marked as not ours — so it waits here
    /// instead. Reclaiming has the same gap the other way round.
    checkouts: Mutex<()>,
    /// Set when a client has asked the daemon to stop. [`run`](crate::run)
    /// watches it. A stored permit rather than a wake-up, so an ask that
    /// arrives before anyone is listening is still heard.
    stopping: tokio::sync::Notify,
}

#[derive(Default)]
struct World {
    entities: Vec<Entity>,
    next_id: u64,
}

impl Daemon {
    /// A daemon that remembers nothing between runs. What the tests want, and
    /// what a second daemon inside one process has to be.
    pub fn new() -> Arc<Daemon> {
        Daemon::with_store(Arc::new(Nowhere))
    }

    /// A daemon that picks up where the last one left off: the projects it was
    /// shown and the checkouts under them, with ownership of each intact — the
    /// one fact that cannot be worked out again later.
    pub fn with_store(store: Arc<dyn Store>) -> Arc<Daemon> {
        let saved = store.load();
        let mut world = World {
            entities: Vec::new(),
            next_id: saved.next_id,
        };
        world
            .entities
            .extend(saved.projects.into_iter().map(Entity::Project));
        world
            .entities
            .extend(saved.worktrees.into_iter().map(Entity::Worktree));
        Arc::new(Daemon {
            world: Mutex::new(world),
            sessions: Mutex::new(HashMap::new()),
            deltas: broadcast::Sender::new(BACKLOG),
            agents: Mutex::new(HashMap::new()),
            hooks: OnceLock::new(),
            state: Mutex::new(default_state_dir()),
            silence: Mutex::new(crate::agent::SILENCE),
            spawning: Mutex::new(()),
            recipes: Mutex::new(HashMap::new()),
            store,
            saving: Mutex::new(()),
            checkouts: Mutex::new(()),
            stopping: tokio::sync::Notify::new(),
        })
    }

    /// Held while a session is being started again — by [`crate::restart`],
    /// which is its only taker. Starting a *new* session does not take it:
    /// two of those are two sessions, which is what was asked for. Two of the
    /// same one are a duplicate, which is what this prevents.
    pub(crate) fn spawn_gate(&self) -> std::sync::MutexGuard<'_, ()> {
        self.spawning.lock().expect("spawn gate")
    }

    /// What a session was started with, for starting it again.
    pub(crate) fn recipe(&self, id: EntityId) -> Option<Spawn> {
        self.recipes.lock().expect("recipes lock").get(&id).cloned()
    }

    /// The same, and the last time anyone may have it: a recipe handed over is
    /// a recipe gone, so a row cannot be started again twice into two sessions
    /// of the same thing. Spent only once something has really taken its
    /// place — a launch that failed leaves the row able to try again.
    pub(crate) fn spend_recipe(&self, id: EntityId) {
        self.recipes.lock().expect("recipes lock").remove(&id);
    }

    /// Held while a checkout on disk and its row are being brought into line.
    /// Everything that changes either takes it first.
    pub(crate) fn checkout_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.checkouts.lock().expect("checkout lock")
    }

    /// Ask the daemon to stop. What a client sends when it has been rebuilt and
    /// the daemon it found has not, and what "stop the background process" in
    /// the app does.
    pub fn stop(&self) {
        self.stopping.notify_one();
    }

    /// Resolves when someone has asked it to stop.
    pub async fn stopped(&self) {
        self.stopping.notified().await;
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

    /// How long a session may show nothing before its row stops claiming it is
    /// working. See [`crate::agent::SILENCE`].
    pub fn silence(&self) -> Duration {
        *self.silence.lock().expect("silence")
    }

    /// Shorten it. For a test about a minute that has no minute to spend.
    pub fn with_silence(&self, silence: Duration) {
        *self.silence.lock().expect("silence") = silence;
    }

    /// Serve hook callbacks on this listener. Called once, at startup.
    pub fn with_hooks(&self, server: Arc<HookServer>) {
        let _ = self.hooks.set(server);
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
                // Not known yet: the argv this is about does not exist until
                // `make` has run. Filled in by `note_freedoms` afterwards.
                permission_mode: None,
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
        // **`make` has run; from the next line the child can already be
        // talking**, because a session starts its child and its reader thread
        // together — so only what `make` put in place will hear it. Two things
        // rest on that: `Daemon::start_agent_with` registers the agent inside
        // `make`, and the test that guards it (`agent::launch`, "known before
        // its child can say anything") pins the old window shut by holding the
        // sessions map, which is taken *below* the spawn. Take it above and
        // that test still passes while guarding nothing.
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
                // What it would take to run this again, which is the whole of
                // what starting it again needs for anything but an agent.
                self.recipes
                    .lock()
                    .expect("recipes lock")
                    .insert(id, what.clone());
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

    fn exited(&self, id: EntityId, code: Option<i32>) {
        // **Tell the machine first.** Everything else that can move a row —
        // a hook still in the queue, a progress byte still in the pipe, someone
        // attaching to read the last screen, the timer coming round — is
        // refused once it knows, and every one of those would otherwise repaint
        // a dead session as working, finished or read.
        //
        // A machine that is not here to be told is therefore worth a line: the
        // reader is still draining behind the waiter, and a progress byte out
        // of that buffer, handed to a machine that never heard this, repaints
        // a dead row as running.
        if let Some(agent) = self.agents.lock().expect("agents lock").get_mut(&id) {
            agent.machine.exited();
        } else {
            crate::log(format_args!(
                "session {} exited with no status machine to tell. Ordinary for a plain \
                 shell; for an agent it means nothing refuses what its output says next",
                id.0
            ));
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
        self.store.save(&saved);
    }
}

/// Whether this is one of the things the next daemon should find. Projects and
/// the checkouts under them are; sessions are not, because their processes go
/// when the daemon does.
fn outlives_us(entity: &Entity) -> bool {
    matches!(entity, Entity::Project(_) | Entity::Worktree(_))
}
