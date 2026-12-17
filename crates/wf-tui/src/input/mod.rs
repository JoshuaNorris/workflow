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
pub mod route;

pub use keymap::Keymap;
pub use route::Route;

/// A key with no modifier information. The vocabulary is ours, not termina's
/// — that is what confines the terminal library to two files (D1) and what lets the tests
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

impl Key {
    /// What to call this key in a hint or the help screen. ASCII words rather
    /// than symbols: `up` reads the same in every terminal, and an arrow glyph
    /// in a conhost raster font does not read at all.
    pub fn name(&self) -> String {
        match self {
            Key::Char(' ') => "space".to_string(),
            Key::Char(c) => c.to_string(),
            Key::Up => "up".to_string(),
            Key::Down => "down".to_string(),
            Key::Left => "left".to_string(),
            Key::Right => "right".to_string(),
            Key::Home => "home".to_string(),
            Key::End => "end".to_string(),
            Key::PageUp => "pgup".to_string(),
            Key::PageDown => "pgdn".to_string(),
            Key::Enter => "enter".to_string(),
            Key::Esc => "esc".to_string(),
            Key::Tab => "tab".to_string(),
            Key::Backspace => "backspace".to_string(),
            Key::Delete => "del".to_string(),
            Key::Insert => "ins".to_string(),
            Key::F(n) => format!("f{n}"),
        }
    }
}

impl KeyChord {
    /// The chord as a person would type it: `ctrl+q`, `pgup`, `v`.
    pub fn name(&self) -> String {
        let mut out = String::new();
        for (held, prefix) in [
            (self.mods.ctrl, "ctrl+"),
            (self.mods.alt, "alt+"),
            (self.mods.shift, "shift+"),
        ] {
            if held {
                out.push_str(prefix);
            }
        }
        out.push_str(&self.key.name());
        out
    }
}

/// So a test that does not care about modifiers can write `Key::Down`.
impl From<Key> for KeyChord {
    fn from(key: Key) -> KeyChord {
        KeyChord::plain(key)
    }
}

/// A mouse event, in our vocabulary, at zero-based screen coordinates. Only
/// what the app acts on is translated: the wheel, and the left button.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mouse {
    pub kind: MouseKind,
    pub col: u16,
    pub row: u16,
    /// What was held with it (T25). **Nothing of ours reads this** — no
    /// gesture in the app means something different with Ctrl down — and it is
    /// carried for one reason: a child that asked for mouse reports is
    /// entitled to a true one, and xterm says the modifiers inside the button
    /// number. Without the field there was nothing to say them *from*, so a
    /// Ctrl+click was reported to the child as an ordinary click: wrong rather
    /// than missing, and Ctrl+click is the open-a-link gesture in every
    /// terminal.
    pub mods: Mods,
}

impl Mouse {
    /// One with nothing held, which is every one the app itself does anything
    /// about.
    pub const fn plain(kind: MouseKind, col: u16, row: u16) -> Mouse {
        Mouse {
            kind,
            col,
            row,
            mods: Mods::NONE,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MouseKind {
    WheelUp,
    WheelDown,
    /// The left button going down.
    Click,
    /// The pointer moving with the left button held.
    Drag,
    /// The left button coming back up.
    Release,
}

/// What the app can be asked to do. Every binding resolves to one of these, and
/// `update` dispatches on nothing else.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Action {
    SelectNext,
    SelectPrev,
    Collapse,
    CollapseAll,
    ExpandAll,
    Toggle,
    /// Right: into the conversation on a session, an unfold anywhere else.
    Open,
    /// Page the pane back through its history, and forward again.
    PageUp,
    PageDown,
    /// Esc: back to the live screen from a pane scrolled back, and out of the
    /// app otherwise.
    Quit,
    /// Throw away everything the renderer remembers, put the host terminal
    /// back into the modes the app runs in, and paint the whole frame again.
    Redraw,
    /// Every key there is, read back out of the map that binds them.
    Help,
    /// The fuzzy finder over every session, and the harness's named actions.
    Jump,
    /// Start an agent: a branch, a first instruction, a row of its own.
    NewTask,
    /// Say something to the selected session without taking its pane.
    Prompt,
    /// Backspace: put the selected conversation away. Its row goes at once and
    /// the daemon moves it out of `--resume`'s list in the background. On a
    /// project, archive it after asking, or bring an archived one back.
    Archive,
    /// `u`: list the conversations this project has had put away, recent ones
    /// first, and bring the chosen one back as a row.
    Unarchive,
    /// `w`: mark the selected session as waiting on something outside the app,
    /// or take the mark off again.
    Waiting,
    /// `s`: mute the selected session, or the project the cursor is in, so it
    /// makes no sound; or unmute it.
    Mute,
    /// `t`: put the project the cursor is in below the second line, as one
    /// for later, or bring it back up.
    Later,
    /// `1`: mark the project the cursor is in as top priority, or take the
    /// mark off.
    Priority,
    /// `e`: say you are working on the project the cursor is in from another
    /// app, so its time counts, or that you have stopped.
    Elsewhere,
    /// `c`: where the time went today, by account, project and ticket, and
    /// the day as it happened.
    Time,
    /// Show the time for this day or week. Not bindable, like `Select`: it is
    /// how the time panel steps from one day to the next through the same
    /// dispatch as every key.
    ShowTime(crate::model::time::TimeView),
    /// Point the app at another folder. It stays pointed at it, restarts
    /// included.
    AddProject,
    /// Take a project out of the list. Nothing on disk is touched — which is
    /// the whole difference between this and putting a worktree away, and why
    /// the two are worded as carefully as they are.
    Forget,
    /// Let new tasks in this project be given a checkout of their own, or stop
    /// offering that. Off for every project until somebody turns it on.
    ToggleIsolated,
    /// Choose which Claude account this project runs as, or give the choice
    /// back to the accounts file.
    SetAccount,
    /// Pick the selected project up to put it somewhere else in the list. Not
    /// a thing to do by accident, so it is a mode: while it lasts the arrows
    /// move the project instead of the cursor, Enter puts it down and Esc puts
    /// the list back as it was.
    Reorder,
    /// What the arrows, Enter and Esc mean while a project is held. Not
    /// bindable: `route` hands them out itself for as long as the mode lasts,
    /// and nothing else produces them.
    ReorderUp,
    ReorderDown,
    ReorderPlace,
    ReorderCancel,
    /// Stop the background process and leave. The one way to end every session
    /// deliberately rather than by closing what they are running in.
    StopDaemon,
    /// Say the project the cursor is in is a copy of one on another machine,
    /// so the two are listed once (M3.27). On one already linked it asks
    /// first: add another copy, or tell them apart.
    Link,
    /// Link the project the cursor is in to this one. Not bindable: the
    /// list of candidates finishes through it, as jump does through `Select`.
    LinkTo(u64),
    /// Tell the copies of the linked project the cursor is in apart again.
    /// Not bindable: only the question on a linked project finishes through
    /// it, so a split is always a choice made on purpose.
    Unlink,
    /// Start a new task in this copy of a linked project, on its machine. Not
    /// bindable: the "where should it run?" list finishes through it.
    RunOn(u64),
    /// Move the selected session to another machine, with its conversation and
    /// its work (M3.29): opens the list of machines to choose from.
    MoveSession,
    /// Move the selected session to this copy of its project. Not bindable:
    /// that list finishes through it.
    MoveTo(u64),
    /// Put the cursor on this node, unfolding whatever hides it.
    ///
    /// Not bindable — no chord produces it, so it never reaches the help
    /// screen. It exists so the jump list can finish through the same dispatch
    /// as every key, rather than growing a path of its own into the model.
    Select(u64),
}

impl Action {
    /// What this action *does*, in the words the footer and the help screen
    /// both use. The label belongs to the action so the two cannot describe the
    /// same key differently — and both group by it, so two actions that share a
    /// label deliberately share one line and pool their keys, which is what
    /// makes `up` and `down` one "move" rather than two.
    pub fn label(&self) -> &'static str {
        match self {
            Action::SelectNext | Action::SelectPrev => "move",
            Action::Collapse => "fold",
            Action::CollapseAll | Action::ExpandAll => "fold all",
            Action::Toggle => "toggle",
            // Both halves, because help lists every key without knowing where
            // the cursor is. The footer, which does know, says just "type" and
            // only where Enter would do it.
            Action::Open => "go in, or unfold",
            Action::PageUp | Action::PageDown => "scroll",
            Action::Quit => "quit",
            Action::Redraw => "redraw everything",
            Action::Help => "keys",
            Action::Jump => "jump to",
            Action::NewTask => "new task",
            Action::Prompt => "say something",
            Action::Archive => "archive, or bring a project back",
            Action::Unarchive => "bring back an archived conversation",
            Action::Waiting => "mark as waiting",
            Action::Mute => "mute or unmute a session or project",
            Action::Later => "move a project to later, or back",
            Action::Priority => "mark a project as top priority, or not",
            Action::Elsewhere => "working on a project in another app, or not",
            Action::Time | Action::ShowTime(_) => "where the time went",
            Action::AddProject => "add a project",
            Action::Forget => "forget this project",
            Action::SetAccount => "choose this project's account",
            Action::ToggleIsolated => "checkouts per task, on or off",
            Action::StopDaemon => "stop everything and quit",
            Action::Reorder => "reorder projects",
            Action::ReorderUp | Action::ReorderDown => "move",
            Action::ReorderPlace => "place",
            Action::ReorderCancel => "cancel",
            Action::Select(_) => "jump to",
            Action::Link | Action::LinkTo(_) | Action::Unlink => {
                "same project as one on another machine, or not"
            }
            Action::RunOn(_) => "new task",
            Action::MoveSession | Action::MoveTo(_) => "move this session to another machine",
        }
    }
}
