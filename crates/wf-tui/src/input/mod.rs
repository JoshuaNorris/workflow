//! Keys in, actions out — in three stages (D5).
//!
//! 1. [`chord`] normalises whatever the terminal sent into a [`KeyChord`], once,
//!    at the boundary. Terminals disagree about how a key arrives; this is where
//!    the disagreement dies.
//! 2. [`route`] decides *who* the chord belongs to — the pane, an overlay, the
//!    tree — in one ordered chain with early returns.
//! 3. [`keymap`] turns the ones the tree gets into an [`Action`].
//!
//! `update` only ever sees an `Action` or a `Route`, never a keycode. That is
//! what keeps the help screen generable and rebinding possible without touching
//! a line of `update`.

pub mod chord;
pub mod keymap;
pub mod paste;
pub mod route;

pub use keymap::Keymap;
pub use paste::{Coalescer, Input};
pub use route::Route;

/// A key with no modifier information. The vocabulary is ours, not crossterm's
/// — that is what confines crossterm to two files (D1) and what lets the tests
/// drive the app with no terminal at all.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Enter,
    Esc,
    Tab,
    Backspace,
    Delete,
    Insert,
    F(u8),
}

/// Which modifiers were held. Three bools rather than a bitflag crate: the set
/// is closed, and `chord.mods.ctrl` reads better than a mask at every call site.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    pub const NONE: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: false,
    };
    pub const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    pub const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
    };
    pub const SHIFT: Mods = Mods {
        ctrl: false,
        alt: false,
        shift: true,
    };

    pub fn is_none(&self) -> bool {
        *self == Mods::NONE
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct KeyChord {
    pub key: Key,
    pub mods: Mods,
}

impl KeyChord {
    pub const fn new(key: Key, mods: Mods) -> KeyChord {
        KeyChord { key, mods }
    }

    pub const fn plain(key: Key) -> KeyChord {
        KeyChord::new(key, Mods::NONE)
    }

    pub const fn ctrl(key: Key) -> KeyChord {
        KeyChord::new(key, Mods::CTRL)
    }

    pub const fn char(c: char) -> KeyChord {
        KeyChord::plain(Key::Char(c))
    }
}

/// So a test that does not care about modifiers can write `Key::Down`.
impl From<Key> for KeyChord {
    fn from(key: Key) -> KeyChord {
        KeyChord::plain(key)
    }
}

/// What the app can be asked to do. Every binding resolves to one of these, and
/// `update` dispatches on nothing else.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    SelectNext,
    SelectPrev,
    Collapse,
    Expand,
    CollapseAll,
    ExpandAll,
    Toggle,
    /// Enter: into the pane on a session, a fold anywhere else.
    Open,
    Quit,
}

impl Action {
    /// For the footer now and the help overlay at M3.7 — the label belongs to
    /// the action, so the two cannot describe the same key differently.
    pub fn label(&self) -> &'static str {
        match self {
            Action::SelectNext | Action::SelectPrev => "move",
            Action::Collapse | Action::Expand => "fold",
            Action::CollapseAll | Action::ExpandAll => "fold all",
            Action::Toggle => "toggle",
            Action::Open => "type",
            Action::Quit => "quit",
        }
    }
}
