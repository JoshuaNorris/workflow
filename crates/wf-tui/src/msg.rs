//! What comes in, and what goes out.
//!
//! `Msg` is everything that can wake the app: a key, output from the pane's
//! child, a snapshot delta at M3.5. `Effect` is everything the app asks the
//! outside world for. Keeping both as plain data is what makes the loop
//! swappable — the tests push `Msg`s straight in and read `Effect`s straight
//! out, with no terminal and no runtime in the way.

use crate::input::KeyChord;

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Msg {
    Key(KeyChord),
    /// Text the terminal says was pasted, or that the paste coalescer decided
    /// was (X4). One message, however many lines.
    Paste(String),
    /// The terminal changed size. Carries no size: the next frame measures it,
    /// which is the only measurement Rule 1 trusts.
    Resize,
    /// Bytes from the pane's child, in the order it wrote them.
    PaneOutput(Vec<u8>),
    /// The pane's child exited, with its code when the platform gave one.
    PaneExited(Option<i32>),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Leave. A flag on the model would have worked; an effect means the one
    /// thing `update` currently asks for goes out the same door as everything
    /// that comes later, so the drain is exercised rather than merely declared.
    Quit,
    /// Bytes for the pane's child: what was typed or pasted into it, already
    /// spelled for its modes, and the emulator's own answers — the cursor
    /// report ConPTY blocks on, device attributes.
    PaneWrite(Vec<u8>),
}
