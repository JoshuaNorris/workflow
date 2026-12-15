//! The world: the entities a client sees, the sessions behind them, and the
//! stream of changes to both.
//!
//! Two files, and the cut is where the question changes. **Here** is the
//! daemon itself: what it holds, the locks that say in which order it may be
//! touched, the knobs a test turns, and starting a session under it.
//! [`world`] is the rows and the stream of changes to them — making one,
//! changing one, taking one away, and writing out the half that outlives the
//! process.
//!
//! The invariant that binds the two: every change is made and broadcast under
//! the one lock, and a subscriber takes its snapshot and joins the broadcast
//! under that same lock — so a client can neither miss a change nor see one
//! twice. [`world`] is where that is kept and why `deltas` stays private.
//!
//! The half of it that outlives the process — projects and the checkouts under
//! them — goes to a [`Store`](crate::store::Store) as it changes. Sessions do
//! not: they die with the daemon that started them.

mod marks;
mod muting;
mod world;

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

use tokio::sync::broadcast;

use wf_agent::conversations::Cache;
use wf_agent::hooks::HookServer;
use wf_core::proto::{Entity, EntityId, Event, Session as SessionRow};
use wf_core::status;

use crate::agent::Agent;
use crate::conversations::Past;
use crate::session::{Session, SessionEvent, Spawn};
use crate::store::{Nowhere, Store};

use world::World;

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
    /// Who is told when a row changes.
    ///
    /// **Private on purpose, with [`Daemon::announce`] in front of it.** A
    /// `pub(crate)` field would hand every module `subscribe`, and a subscriber
    /// that joined without the world lock is the one thing the invariant above
    /// forbids. See [`world`].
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
    /// The conversations that are rows but not running: what each one is, so
    /// that picking one up needs nothing from the person but the row. See
    /// [`crate::conversations`].
    ///
    /// Taken for a moment and never held across another lock.
    pub(crate) past: Mutex<HashMap<EntityId, Past>>,
    /// What the last look at the conversations on disk learned, so a
    /// transcript nobody has written to is not read again.
    pub(crate) transcripts: Mutex<Cache>,
    /// Whether this daemon looks at the disk for conversations at all. Off
    /// until the binary turns it on: a daemon inside a test has no business
    /// listing the home directory of whoever is running it.
    pub(crate) watching: AtomicBool,
    /// Conversations that have been seen on disk at some point, so that one
    /// *not* there any more can be told from one that never was. A task that
    /// died before it saved anything has no transcript to lose; one whose
    /// transcript was archived had one and no longer does.
    pub(crate) on_disk: Mutex<HashSet<String>>,
    /// Conversations being put away right now. Their rows are already gone, and
    /// their transcripts are still in the folder until the move is done, so
    /// the scan must not list them again in between.
    pub(crate) archiving: Mutex<HashSet<String>>,
    /// Saved conversations whose transcript has gone from the folder — put away
    /// by something else. If one comes back while a process still has it open,
    /// that is the CLI writing it again, not a conversation to list.
    pub(crate) put_away: Mutex<HashSet<String>>,
    /// Conversations marked as waiting, by the CLI's id. Written down, so the
    /// mark is still there when the conversation comes back as a row after a
    /// restart. A leaf lock: taken for a moment, never across another.
    pub(crate) waiting: Mutex<HashSet<String>>,
    /// Conversations muted, by the CLI id for them: the id the sound hook is
    /// handed, which is why it is written down this way. A leaf lock, like
    /// `waiting`.
    pub(crate) muted: Mutex<HashSet<String>>,
    /// Where the CLI's config directory is, when it is not where the
    /// environment says. A test's, and nothing else's.
    pub(crate) config_root: Mutex<Option<PathBuf>>,
    /// Where the accounts file is, when it is not in the home directory. A
    /// test's, and nothing else's.
    pub(crate) accounts_file: Mutex<Option<PathBuf>>,
    /// Set when a client has asked the daemon to stop. [`run`](crate::run)
    /// watches it. A stored permit rather than a wake-up, so an ask that
    /// arrives before anyone is listening is still heard.
    stopping: tokio::sync::Notify,
    /// The record of working time (M2.9). Keeps nothing until the binary says
    /// where; see [`crate::diary`].
    pub(crate) diary: crate::diary::Diary,
    /// Each box's record, copied here so this machine's answers count time
    /// spent there too (M3.28). Keeps nothing until the binary says where.
    pub(crate) boxes: crate::diary::far::Boxes,
    /// The branch each project's own folder is on, as git last said, for the
    /// record: a session there has no checkout row to read one off. A leaf
    /// lock, which may be taken under the world lock and never the other way.
    pub(crate) branches: Mutex<HashMap<EntityId, String>>,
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
        let waiting: HashSet<String> = saved.waiting.iter().cloned().collect();
        let muted: HashSet<String> = saved.muted.iter().cloned().collect();
        let mut world = World {
            entities: Vec::new(),
            next_id: saved.next_id,
        };
        // Nobody is working in another app on behalf of a daemon that was not
        // running: the mark starts again from nothing.
        world.entities.extend(
            saved
                .projects
                .into_iter()
                .map(|p| Entity::Project(wf_core::proto::Project { elsewhere: 0, ..p })),
        );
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
            past: Mutex::new(HashMap::new()),
            transcripts: Mutex::new(Cache::default()),
            watching: AtomicBool::new(false),
            on_disk: Mutex::new(HashSet::new()),
            archiving: Mutex::new(HashSet::new()),
            put_away: Mutex::new(HashSet::new()),
            waiting: Mutex::new(waiting),
            muted: Mutex::new(muted),
            config_root: Mutex::new(None),
            accounts_file: Mutex::new(None),
            stopping: tokio::sync::Notify::new(),
            diary: crate::diary::Diary::default(),
            boxes: crate::diary::far::Boxes::default(),
            branches: Mutex::new(HashMap::new()),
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
                model: None,
                waiting: false,
                muted: false,
                updated: crate::conversations::now(),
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

    pub fn session(&self, id: EntityId) -> Option<Arc<Session>> {
        self.sessions
            .lock()
            .expect("sessions lock")
            .get(&id)
            .cloned()
    }

    /// The session, waiting a moment for one that is still starting.
    ///
    /// A new task's row is announced before its child has been spawned, so a
    /// client that reacts to the row at once can ask for a screen the daemon
    /// does not have yet. A row with no session behind it is that case, and
    /// only for as long as the spawn takes; a row that is not there at all is
    /// answered straight away.
    pub async fn session_soon(&self, id: EntityId) -> Option<Arc<Session>> {
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(found) = self.session(id) {
                return Some(found);
            }
            let has_row = self.with_world(|entities| {
                entities
                    .iter()
                    .any(|e| matches!(e, Entity::Session(s) if s.id == id))
            });
            if !has_row || tokio::time::Instant::now() >= until {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}
