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

/// A conversation that has been put away, as a list shows it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Archived {
    /// The conversation's own id, which `Unarchive` takes back.
    pub id: String,
    pub title: String,
    /// When it was last written to, in seconds since the epoch. That is the
    /// moment it was put away, give or take: nothing writes to a conversation
    /// that is not there.
    pub updated: u64,
}

mod time;
pub use time::{Span, TimeReport};

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: EntityId,
    pub name: String,
    pub path: String,
    /// Whether a new task here may be given a checkout of its own. Off unless
    /// somebody turned it on for this project: most projects are worked in
    /// where they are, and a layer of checkouts nobody asked for is a layer to
    /// click through. A default on the wire, so a document written before this
    /// existed reads as every project being off.
    #[serde(default)]
    pub isolated: bool,
    /// Which Claude account this project's conversations belong to, by the id
    /// the accounts file gives it — empty where nothing says. Worked out by the
    /// daemon from that file, unless [`Project::pinned`].
    #[serde(default)]
    pub account: String,
    /// Whether somebody chose `account` for this project, rather than the file
    /// saying so. A choice survives the file changing; a reading of the file
    /// follows it.
    #[serde(default)]
    pub pinned: bool,
    /// Whether somebody put this project below the second line, as one they
    /// are probably not working on this week. Nothing about the project
    /// changes but where it is listed. A default on the wire, so a document
    /// written before this existed reads as every project being current.
    #[serde(default)]
    pub later: bool,
    /// Whether somebody archived this project: it is listed in the folder at
    /// the bottom rather than among the others, and its conversations were put
    /// away with it. Starting a new session in it takes it back out. A default
    /// on the wire for the same reason as the rest.
    #[serde(default)]
    pub archived: bool,
    /// Whether somebody marked this project as the one that matters most right
    /// now. It stands out in the list, and its sessions are given longer to sit
    /// waiting before the time record stops counting them, because it is the
    /// one most likely to have sent its person off to another app. A default
    /// on the wire for the same reason as the rest.
    #[serde(default)]
    pub priority: bool,
    /// When somebody said they were working on this project in another app,
    /// in seconds since the epoch, or 0 when nobody is. Time counts for it
    /// until they say otherwise, the machine sleeps, or nobody touches it for
    /// a quarter of an hour. Not kept across a restart: a daemon that was not
    /// running cannot vouch for anyone having worked.
    #[serde(default)]
    pub elsewhere: u64,
    /// The Claude agent this project talks to (`hanz`, for `claude --agent
    /// hanz`), or empty for an ordinary project. An agent project is its
    /// folder seen through one agent: everything started in it is started as
    /// that agent, and only the conversations that agent had are listed in it
    /// — so one folder can be several projects, one per agent, beside the
    /// ordinary one. A default on the wire for the same reason as the rest.
    #[serde(default)]
    pub agent: String,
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
    /// The freedoms this session was launched with, as the CLI was told them
    /// — read back out of its own argv, so it is what happened rather than
    /// what was intended. `None` for a session launched without any such flag,
    /// which is every session that is not an agent; a client shows nothing
    /// rather than guessing at a default it cannot know.
    pub permission_mode: Option<String>,
    /// The model it is running on, as the CLI names it (`claude-opus-5-5`):
    /// the one that wrote its latest reply, or before there is one, what it
    /// was launched with (which may be an alias, `opus`). `None` where nobody
    /// knows. A default on the wire for the same reason as the rest.
    #[serde(default)]
    pub model: Option<String>,
    /// When it last did anything, in seconds since the epoch, or 0 where nobody
    /// knows. What the list is ordered by, newest first. A default on the wire
    /// for the same reason as the rest.
    #[serde(default)]
    pub updated: u64,
    /// Whether somebody marked this one as waiting on something outside the
    /// app. The daemon holds it and drops it when the session starts working
    /// again; what it looks like, and what outranks it, is the client's to
    /// decide. A default on the wire for the same reason as the rest.
    #[serde(default)]
    pub waiting: bool,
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
    /// Put a conversation away: its row goes at once, whatever is running it
    /// is ended, and its transcript is moved out of where `claude --resume`
    /// looks. Nothing is deleted. Refused for one open in another window.
    Archive {
        session: EntityId,
    },
    /// Put a conversation away even though it is marked open in another
    /// window. For when that mark is wrong — whatever left it behind is gone,
    /// or never was a window — and the row cannot otherwise be got rid of.
    ArchiveAnyway {
        session: EntityId,
    },
    /// Ask which conversations of a project have been put away, newest first.
    /// Answered, to the one who asked, with `Archived`.
    ListArchived {
        project: EntityId,
    },
    /// Bring a put-away conversation back: its transcript goes back where
    /// `claude --resume` looks, and it is a row of its project again. `id` is
    /// the conversation's own, as `Archived` gave it.
    Unarchive {
        project: EntityId,
        id: String,
    },
    /// Mark a session as waiting on something outside the app, or take the mark
    /// off. The daemon also takes it off by itself when the session starts
    /// working again.
    SetWaiting {
        session: EntityId,
        on: bool,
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
        /// An agent the folder defines, to add the folder as that agent's
        /// project rather than as an ordinary one. Empty for an ordinary one.
        #[serde(default)]
        agent: String,
    },
    /// Take a project out of the list, with its checkouts' rows and whatever is
    /// running in it. **Nothing on disk is touched** unless `put_away` says so
    /// — and it only ever says so because the person ticked a box in the
    /// confirmation, which is what keeps this a different verb from `Reclaim`.
    Forget {
        project: EntityId,
        /// Put away the checkouts this app cut, before the rows that record
        /// that it cut them go.
        ///
        /// The row is the only place ownership lives, and it cannot outlive
        /// the project: a record matched back up by path would one day claim a
        /// directory somebody else has since put there, and offer to delete
        /// it. So forgetting is the last moment the ownership can be spent,
        /// and this is the person spending it.
        put_away: bool,
    },
    /// Move a project's folder somewhere else on this machine, and everything
    /// that is kept by its path with it: the row, the checkouts git links to
    /// it, and its conversations under every account. Refused while anything
    /// is running in it, and undone if any part of it fails. Answered, to the
    /// one who asked, with `Moved`.
    MoveProject {
        project: EntityId,
        to: String,
    },
    /// Turn isolated checkouts on or off for a project. Nothing already cut is
    /// touched either way: this decides what the next task is offered.
    SetIsolated {
        project: EntityId,
        on: bool,
    },
    /// Move a project below the second line, or back above it. Only where it
    /// is listed changes.
    SetLater {
        project: EntityId,
        on: bool,
    },
    /// Archive a project, or bring it back. Archiving puts every conversation
    /// in it away and ends whatever is running them, except one open in
    /// another window, which is not ours to end. Bringing it back only moves
    /// the project: its conversations stay put away.
    SetArchived {
        project: EntityId,
        on: bool,
    },
    /// Mark a project as top priority, or take the mark off.
    SetPriority {
        project: EntityId,
        on: bool,
    },
    /// Say somebody is working on a project in another app, so its time
    /// counts, or that they have stopped.
    SetElsewhere {
        project: EntityId,
        on: bool,
    },
    /// Choose a project's account, or give the choice back to the accounts
    /// file with `None`. Nothing already running is touched: it decides what
    /// the project lists and what the next task starts as.
    SetAccount {
        project: EntityId,
        account: Option<String>,
    },
    /// Put the projects in this order. Ids it does not know are ignored, and a
    /// project it does not list keeps its place after the ones it does, so a
    /// client that has not yet heard of a project somebody else just added
    /// cannot lose it. Answered, to everyone, with `Ordered`.
    OrderProjects {
        order: Vec<EntityId>,
    },
    /// What the record of working time says about `from` to `to`, in seconds
    /// since the epoch. Answered, to the one who asked, with `Time`.
    Time {
        from: u64,
        to: u64,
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

/// What becomes of a request made while there is no daemon to send it to.
///
/// The client keeps one connection open for as long as it runs and dials again
/// the moment it drops, so "disconnected" is normally a second or two rather
/// than a state anyone sits in. What is at stake is only what happens to
/// something asked for inside that window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keep {
    /// Dropped. A key typed at nothing really is stale by the time there is
    /// something to type at, and the rest of these the client asks again for
    /// itself as soon as the link is back.
    WhileConnected,
    /// Held across the reconnect and sent when the link is up. A person
    /// confirmed or chose this and was given no other sign that it happened,
    /// so it is not the client's to throw away. The words are what they are
    /// told if it never gets through.
    UntilSent(&'static str),
}

impl Request {
    /// Which of the two this is.
    ///
    /// **Exhaustive on purpose.** A message added to the wire does not compile
    /// until it has chosen a side, which is the only way the next one is not
    /// silently thrown away at the first blip — which is how this was found.
    pub fn keep(&self) -> Keep {
        match self {
            // The link says its own hello on every connection it makes.
            Request::Hello { .. } => Keep::WhileConnected,
            // Asked again the moment the link is up, and the snapshot that
            // answers it re-attaches the pane and re-sizes it.
            Request::Subscribe
            | Request::Attach { .. }
            | Request::Detach { .. }
            | Request::Resize { .. } => Keep::WhileConnected,
            // Keys, and scrollback for a screen about to be redrawn from a
            // fresh snapshot anyway.
            Request::Input { .. } | Request::History { .. } => Keep::WhileConnected,
            Request::Start { .. } => Keep::UntilSent("starting that agent"),
            Request::Prompt { .. } => Keep::UntilSent("sending that prompt"),
            Request::StartAgain { .. } => Keep::UntilSent("starting that session again"),
            Request::Archive { .. } | Request::ArchiveAnyway { .. } => {
                Keep::UntilSent("archiving that conversation")
            }
            // Asked for to be looked at: if the link was down, the person is
            // still at the screen and presses it again.
            Request::ListArchived { .. } => Keep::WhileConnected,
            Request::Unarchive { .. } => Keep::UntilSent("bringing that conversation back"),
            Request::SetWaiting { .. } => Keep::UntilSent("marking that session as waiting"),
            Request::Reclaim { .. } => Keep::UntilSent("putting that checkout away"),
            Request::AddProject { .. } => Keep::UntilSent("adding that project"),
            Request::Forget { .. } => Keep::UntilSent("forgetting that project"),
            Request::MoveProject { .. } => Keep::UntilSent("moving that project's folder"),
            Request::SetIsolated { .. } => Keep::UntilSent("changing that project's setting"),
            Request::SetLater { .. } => Keep::UntilSent("moving that project"),
            Request::SetArchived { .. } => Keep::UntilSent("archiving that project"),
            Request::SetPriority { .. } => Keep::UntilSent("marking that project"),
            Request::SetElsewhere { .. } => Keep::UntilSent("marking that project"),
            Request::SetAccount { .. } => Keep::UntilSent("changing that project's account"),
            Request::OrderProjects { .. } => Keep::UntilSent("putting the projects in that order"),
            // Asked for to be looked at, like the archived list.
            Request::Time { .. } => Keep::WhileConnected,
            // Never sent through the link at all: the binary writes this one
            // itself, on its way out, because it has to be on the socket
            // before the process goes. One held and delivered later would stop
            // a daemon the person had since gone back to using.
            Request::Shutdown => Keep::WhileConnected,
        }
    }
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
    /// A `MoveProject` finished. Everyone hears the row's new path as an
    /// `Upserted`; this tells the one who asked that the whole move is done,
    /// which a changed row on its own does not.
    Moved {
        project: EntityId,
    },
    /// The projects are in a new order: every one there is, first to last. Sent
    /// to everyone when somebody moves one, and the only thing that says so;
    /// an `Upserted` project keeps the place it already had.
    Ordered {
        projects: Vec<EntityId>,
    },
    /// What `ListArchived` found: the project's put-away conversations, most
    /// recently active first. Empty when there are none.
    Archived {
        project: EntityId,
        conversations: Vec<Archived>,
    },
    /// What `Time` asked for.
    Time(TimeReport),
    /// Today so far, from local midnight: sent to everyone once a minute, and
    /// whenever something that changes it is marked. What a client shows
    /// without having to ask, and its clock for anything that counts up.
    Today(TimeReport),
    /// A session's child has gone. Its last screen stays.
    Exited {
        session: EntityId,
        code: Option<i32>,
    },
    Error {
        message: String,
    },
}
