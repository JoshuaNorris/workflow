//! The agent pane's screen: the seam, the screen the daemon sends, and the
//! widget that draws it.
//!
//! * [`screen`] — `ScreenView`, the trait. Layer 3 owns it.
//! * [`remote`] — `RemoteScreen`, a copy of a session's screen kept up to date
//!   from the frames the daemon sends. The emulator is in the daemon (L1 D3);
//!   nothing in this crate parses a byte of a child's output.
//! * [`widget`] — `ScreenWidget`, which draws any `ScreenView`.
//! * [`keys`] — how what is typed is spelled for the child.
//! * [`mouse`] — how the wheel and a click are spelled for a child that asked
//!   for them.

pub mod keys;
pub mod mouse;
pub mod remote;
pub mod screen;
pub mod widget;

pub use keys::{encode_key, encode_paste, InputModes};
pub use mouse::{encode_click, encode_wheel};
pub use remote::RemoteScreen;
pub use screen::ScreenView;
pub use widget::ScreenWidget;
