//! What comes in, and what goes out.
//!
//! `Msg` is everything that can wake the app: a key now, a PTY frame at M3.3, a
//! snapshot delta at M3.5. `Effect` is everything the app asks the outside world
//! for. Keeping both as plain data is what makes the loop swappable — the tests
//! push `Msg`s straight in and read `Effect`s straight out, with no terminal and
//! no runtime in the way.

use crate::input::KeyChord;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Msg {
    Key(KeyChord),
    /// The terminal changed size. Carries no size: the next frame measures it,
    /// which is the only measurement Rule 1 trusts.
    Resize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Leave. A flag on the model would have worked; an effect means the one
    /// thing `update` currently asks for goes out the same door as everything
    /// that comes later, so the drain is exercised rather than merely declared.
    Quit,
    /// A chord destined for the attached agent. Nothing consumes it yet — the
    /// encoding to bytes is Layer 1's job (D5), and the pane that would receive
    /// them arrives at M3.3.
    PaneKey(KeyChord),
}
