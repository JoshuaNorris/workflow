//! The agent pane's screen: the seam Layer 1 fills, and the widget that draws it.
//!
//! * [`screen`] — `ScreenView`, the trait. Layer 3 owns it.
//! * [`widget`] — `ScreenWidget`, which draws any `ScreenView`.
//! * [`local`] and [`pty`] — **scaffolding**: a screen and a shell owned by this
//!   process, so the pane has something live in it before Layers 1 and 2 exist.
//!   Both go when the pane reaches a session through the daemon (M3.5).

pub mod local;
pub mod pty;
pub mod screen;
pub mod widget;

pub use local::LocalScreen;
pub use pty::{LocalPty, PaneIo, Shell};
pub use screen::ScreenView;
pub use widget::ScreenWidget;
