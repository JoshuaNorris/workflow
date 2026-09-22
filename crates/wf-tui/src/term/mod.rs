//! The agent pane's screen: the seam Layer 1 fills, and the widget that draws it.
//!
//! * [`screen`] — `ScreenView`, the trait. Layer 3 owns it.
//! * [`widget`] — `ScreenWidget`, which draws any `ScreenView`.
//! * [`local`], [`pty`] and [`keys`] — **scaffolding**: a screen and a shell
//!   owned by this process, and the spelling of what is typed into it, so the
//!   pane is live before Layers 1 and 2 exist. All three go when the pane
//!   reaches a session through the daemon (M3.5).

pub mod keys;
pub mod local;
pub mod pty;
pub mod screen;
pub mod widget;

pub use keys::{encode_key, encode_paste, InputModes};
pub use local::LocalScreen;
pub use pty::{LocalPty, PaneIo, Shell};
pub use screen::ScreenView;
pub use widget::ScreenWidget;
