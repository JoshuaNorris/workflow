//! Workflow's terminal UI.
//!
//! The crate is a library with a thin binary on top so the whole app can be
//! driven headlessly from `tests/` (Rule 4) — push `Msg`s in, read the
//! `TestBackend` buffer and the `Effect`s back. `main.rs` holds the terminal and
//! the event source and nothing else, which is also what keeps `termina`
//! confined to two files (D1), a rule `tests/structure.rs` enforces along with
//! the 500-line limit (D2, Rule 3).
//!
//! The shape, in one line each:
//!
//! * [`msg`] — `Msg` in, `Effect` out. Both plain data.
//! * [`model`] — everything the view draws, and almost no methods.
//! * [`harness`] — the Layer 4 seam: statuses, badges, named actions.
//! * [`input`] — normalise a chord, route it, look it up.
//! * [`update`] — the only `&mut Model` in the crate.
//! * [`view`] — `&Model` only, and a `LayoutReport` back (Rule 1).
//! * [`overlay`] — modals as trait objects, and the two there are.
//! * [`theme`] — semantic roles, the palettes they resolve to, and what the
//!   terminal can render.
//! * [`term`] — the pane's screen seam, the screen the daemon sends, and the
//!   widget that draws it.
//! * [`launch`] — starting the background process when nothing answers.
//! * [`link`] — the connection to the daemon, kept up on a task of its own.
//! * [`hosts`] — other machines' daemons, each one more link (M3.21).
//! * [`pacer`] — how often a frame is allowed.
//! * [`app`] — the loop that joins them, generic over the backend.
//! * [`browser`] — opening a web address that was clicked.
//! * [`crash`] — where a panic on any thread is noticed, so the loop can stop.
//! * [`sample`] — a hardcoded tree, for the tests.

pub mod app;
pub mod browser;
pub mod clip;
pub mod crash;
pub mod harness;
pub mod hosts;
pub mod input;
pub mod launch;
pub mod link;
pub mod model;
pub mod msg;
pub mod overlay;
pub mod pacer;
pub mod sample;
pub mod term;
pub mod theme;
pub mod update;
pub mod view;

pub use app::{no_modes, run, App, HostModes};
pub use harness::{Badge, Glyph, Harness, HarnessAction, SessionView, StatusKind};
pub use input::{Action, Key, KeyChord, Keymap, Mods, Mouse, MouseKind};
pub use model::Model;
pub use msg::{Effect, Msg, Repaint};
pub use overlay::{Overlay, OverlayOutcome};
pub use update::{update, WHEEL_LINES};
pub use view::{view, LayoutReport};
