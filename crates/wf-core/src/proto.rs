//! The messages.
//!
//! One connection carries both planes (L2's seam): the tree, as a snapshot and
//! then changes to it, and the attached session's screen and input. The shapes
//! follow the plan's `ClientRequest` / `ServerEvent`, cut to what M3.5 uses —
//! and with screen frames where the plan had raw output, because the emulator
//! lives in the daemon now (L1 D3, settled in the overview).
//!
//! Flat entities with parent ids, not a nested tree: the client does its own
//! flattening, and the protocol stays dumb.

use serde::{Deserialize, Serialize};

use crate::screen::{Frame, Line};

/// One id space across projects, worktrees and sessions, so a client can key
/// anything it remembers — a fold, a selection — by id alone.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct EntityId(pub u64);

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: EntityId,
    pub name: String,
    pub path: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Worktree {
    pub id: EntityId,
    pub project: EntityId,
    pub name: String,
    pub path: String,
    /// Whether we cut this one. **Recorded at creation, never inferred from
    /// the path** (the overview's cleanup asymmetry): we may put away a
    /// checkout we made, and must never touch one the user works in.
    pub ours: bool,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Session {
    pub id: EntityId,
    /// A worktree, or the project itself when the session runs in the
    /// project's own directory. The tree is ragged on purpose.
    pub parent: EntityId,
    pub name: String,
    /// Opaque to the daemon and to the wire: an id from Layer 4's status
    /// table, which the client resolves.
    pub status: String,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Entity {
    Project(Project),
    Worktree(Worktree),
    Session(Session),
}

impl Entity {
    pub fn id(&self) -> EntityId {
        match self {
            Entity::Project(p) => p.id,
            Entity::Worktree(w) => w.id,
            Entity::Session(s) => s.id,
        }
    }
}

/// Client to daemon.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Request {
    /// First, always. Anything else before it closes the connection.
    Hello {
        fingerprint: u64,
    },
    /// The tree: one `Snapshot`, then every change to it.
    Subscribe,
    /// Show this session's screen, sized to the client's pane. One session per
    /// connection; attaching another detaches the first.
    Attach {
        session: EntityId,
        cols: u16,
        rows: u16,
    },
    Detach {
        session: EntityId,
    },
    /// Keys and pastes, already spelled for the child's modes.
    Input {
        session: EntityId,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    Resize {
        session: EntityId,
        cols: u16,
        rows: u16,
    },
    /// Scrollback: up to `count` lines from line number `from`, for the
    /// attached session. Answered with `History`.
    History {
        session: EntityId,
        from: u64,
        count: u16,
    },
    /// Start an agent. `parent` is a project — meaning its own working
    /// directory — or a worktree under one.
    Start {
        parent: EntityId,
        /// A branch to cut a worktree for first, or `None` to work where
        /// `parent` already is. Both shapes are first-class (overview).
        branch: Option<String>,
        /// The first thing to ask it. Empty starts it at its own prompt.
        prompt: String,
    },
    /// Say something to a live session without attaching to it. Layer 4 spells
    /// it for the child; the client sends words.
    Prompt {
        session: EntityId,
        text: String,
    },
    /// Start a session again, as a session of its own. An agent picks its
    /// conversation up where it left off; anything else runs the same program
    /// in the same place a second time — the daemon decides which from what it
    /// knows about the row. Refused while the old one is still running.
    ///
    /// Called `Resume` until M2.5 made it mean both, which is a name that
    /// describes what the daemon does nine times in ten and misdescribes the
    /// tenth.
    StartAgain {
        session: EntityId,
    },
    /// Put a worktree away: end its sessions, then remove the checkout. Refused
    /// for a worktree we did not create.
    Reclaim {
        worktree: EntityId,
    },
    /// Register a folder as a project. It stays registered until it is
    /// forgotten, daemon restarts included.
    AddProject {
        path: String,
    },
    /// Take a project out of the list, with its checkouts' rows and whatever is
    /// running in it. **Nothing on disk is touched** — that is what makes this
    /// a different verb from `Reclaim`.
    Forget {
        project: EntityId,
    },
    /// Stop the daemon and everything it holds.
    ///
    /// Sent by a client that has been rebuilt and found a daemon that has not,
    /// and by a person asking for it outright. It is answered before the
    /// handshake as well as after, because a client the daemon has just refused
    /// as incompatible is exactly the one that needs to say it — and a unit
    /// variant named on the wire (L2 D2) survives a wire that has moved on
    /// around it.
    Shutdown,
}

/// Daemon to client.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Event {
    Welcome {
        pid: u32,
    },
    /// The two ends were built against different wires. The daemon closes the
    /// connection after sending this.
    Incompatible {
        daemon_fingerprint: u64,
    },
    Snapshot {
        entities: Vec<Entity>,
    },
    Upserted(Entity),
    Removed(EntityId),
    /// What changed on the attached session's screen.
    Screen(Frame),
    /// Scrollback asked for: `lines[0]` is line number `from`, and so on. Fewer
    /// than asked for, or none, where the lines are gone or never were.
    History {
        session: EntityId,
        epoch: u32,
        from: u64,
        lines: Vec<Line>,
    },
    /// What a `Start` produced, after the `Upserted` that introduced it — so
    /// the client that asked can select the session it just made, and no other
    /// client mistakes someone else's new row for its own.
    Started {
        session: EntityId,
    },
    /// The same, for a project: the client that asked for it gets its cursor
    /// put on it, and nobody else's cursor moves.
    Added {
        project: EntityId,
    },
    /// A session's child has gone. Its last screen stays.
    Exited {
        session: EntityId,
        code: Option<i32>,
    },
    Error {
        message: String,
    },
}
