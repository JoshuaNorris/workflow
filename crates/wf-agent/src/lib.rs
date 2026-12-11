//! Layer 4: what turns a terminal pane into a supervised coding agent.
//!
//! Layers 1–3 move bytes, draw them and store them. This one gives them
//! meaning: how to launch the harness CLI, what it is doing right now, the
//! worktree it works in, and how to say something to it while it runs.
//!
//! * [`agents`] — the agents a folder defines for `claude --agent`, so one can
//!   be checked for before a project is made of it.
//! * [`conversations`] — the conversations the CLI has kept for a folder,
//!   listed off the disk, however they were started.
//! * [`harness`] — what a harness is, and how its argv is built. One entry,
//!   because Josh answered "Claude Code only" (L4 Q1), so the config file that
//!   would merge more of them (M4.6) is cut.
//! * [`hooks`] — the channel the agent reports on: a per-session settings file
//!   with HTTP hooks in it, and the loopback listener they POST to.
//! * [`rehome`] — renaming a folder's conversation directories when the folder
//!   moves, so its history goes with it.
//! * [`known`] — **which build of the CLI every load-bearing fact here was
//!   read off, and what goes quiet if it has changed since** (T22). Read this
//!   one first when something has stopped reporting.
//! * [`status`] — a pure state machine over those reports. No I/O, no clock of
//!   its own: the one part of this layer that must be testable to the corner.
//! * [`trust`] — the one thing this layer writes into a file the CLI owns:
//!   that a checkout we cut ourselves is one it need not ask about (T3).
//! * [`worktree`] — cutting and reclaiming the checkout a task works in.
//! * [`rand`] — session ids and hook tokens.
//!
//! **What this layer never does:** read the screen. Nothing here has access to
//! a grid, and the one transcript it opens is read for a title and nothing else. If Layer 4 needs something the
//! screen knows, Layer 1 turns it into a typed event first — which is what
//! [`status::Machine::progress`] takes.

pub mod accounts;
pub mod agents;
pub mod conversations;
pub mod harness;
pub mod home;
pub mod hooks;
pub mod known;
pub mod rand;
pub mod rehome;
pub mod status;
pub mod trust;
pub mod worktree;

pub use harness::{Harness, Launch, Plan, CLAUDE_CODE};
pub use hooks::{HookEvent, HookServer, Settings};
pub use known::{Finding, Standing, FINDINGS};
pub use status::Machine;
