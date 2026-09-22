//! Workflow's terminal UI.
//!
//! The crate is a library with a thin binary on top so the whole app can be
//! driven headlessly from `tests/` (Rule 4) — feed it `Key`s, read the
//! `TestBackend` buffer back. `main.rs` holds the terminal and the event source
//! and nothing else, which is also what keeps `crossterm` confined to one file
//! (D1).

pub mod input;
pub mod model;
pub mod sample;
pub mod theme;
pub mod update;
pub mod view;

pub use input::{Action, Key};
pub use model::Model;
pub use update::update;
pub use view::{view, LayoutReport};

/// Route a key and apply it. One line today; M3.2 turns the middle of it into
/// the routing chain (pane lock, overlay stack, then the tree).
pub fn handle_key(m: &mut Model, key: Key) {
    if let Some(action) = input::action_for(key) {
        update(m, action);
    }
}
