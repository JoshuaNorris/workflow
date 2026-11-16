//! Stage 3: the action table (D5).
//!
//! A table rather than a `match`, because a table can be read backwards. The
//! footer asks it "what keys do this?" instead of spelling them out, so the
//! hints and the bindings cannot drift apart, and Q6 — rebindable keys — becomes
//! a different `Keymap` rather than a different `update`.
//!
//! **The map was seven bindings, on Josh's call (2026-09-22)**, and M3.6 added
//! Page Up and Page Down for the pane's scrollback. The rule that
//! fell out of cutting it down is worth keeping: a bare letter has to earn its
//! place by doing something no arrow can. `v` and `z` do; `j/k/h/l` did not.
//!
//! M3.7 added `?` and `/`. Both are punctuation rather than letters, so the
//! rule stands: the thing it protects against is a fold-all or a quit fired by
//! mistyping a session name, and neither of these can be.

use super::{Action, Key, KeyChord};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Binding {
    pub chord: KeyChord,
    pub action: Action,
}

const fn bind(chord: KeyChord, action: Action) -> Binding {
    Binding { chord, action }
}

/// The default map. Order matters only for the footer, which shows the first
/// chord bound to each action.
const DEFAULT: &[Binding] = &[
    bind(KeyChord::plain(Key::Down), Action::SelectNext),
    bind(KeyChord::plain(Key::Up), Action::SelectPrev),
    bind(KeyChord::plain(Key::Left), Action::Collapse),
    // Right is the way into a conversation, and still unfolds a project: Enter
    // is not bound to anything now (Josh's choice, 2026-10-05).
    bind(KeyChord::plain(Key::Right), Action::Open),
    bind(KeyChord::char('v'), Action::CollapseAll),
    bind(KeyChord::char('z'), Action::ExpandAll),
    // Space only ever folds.
    bind(KeyChord::char(' '), Action::Toggle),
    // The pane's history, while the tree has the keyboard. Once the pane has
    // it, these belong to the child like every other key, and the wheel is
    // the way back through history.
    bind(KeyChord::plain(Key::PageUp), Action::PageUp),
    bind(KeyChord::plain(Key::PageDown), Action::PageDown),
    // The two overlays. Neither is a letter, which is how they get past the
    // rule below: `?` and `/` are what every other list in every other tool
    // uses, and neither can be hit by mistyping a name.
    bind(KeyChord::char('?'), Action::Help),
    bind(KeyChord::char('/'), Action::Jump),
    // The two letters M4 adds. Both earn their place by the rule below: no
    // arrow starts a task or says something to one, and neither is reachable
    // by mistyping a name, because the tree is not a text field — typing a name
    // happens behind `/`.
    bind(KeyChord::char('n'), Action::NewTask),
    bind(KeyChord::char('p'), Action::Prompt),
    // Backspace puts a conversation away. Not a letter, so mistyping a name
    // cannot do it, and it is undone by `restore`, not by pressing it again —
    // which is why it is one key with no question: nothing is deleted. On a
    // project it archives the whole project, which does ask, and on an
    // archived one it brings it back.
    bind(KeyChord::plain(Key::Backspace), Action::Archive),
    // And the way back. A letter, by the rule below, because nothing else
    // lists what has been put away; it only opens a list to choose from, so a
    // mistyped one costs an Esc.
    bind(KeyChord::char('u'), Action::Unarchive),
    // Parking a session as waiting. A letter, by the rule below: no arrow says
    // "I am waiting on this". It only flips a mark on the row under the cursor
    // and `w` again flips it back, so a mistyped one costs one more press.
    bind(KeyChord::char('w'), Action::Waiting),
    // Muting. A letter, by the rule below: no arrow says "stop ringing for
    // this". `s` for silence, because `m` already picks a project up. It only
    // flips a mark, on the session under the cursor or else its project, and
    // `s` again flips it back.
    bind(KeyChord::char('s'), Action::Mute),
    // Putting a project away for later. A letter, by the rule below: no arrow
    // says "not this week", and `t` is for "this week": it moves the project
    // between "this week" and later. It only moves it between the lines, and
    // `t` again moves it back, so a mistyped one costs one more press. Not
    // `l`, which is a direction the arrows already cover (Q5).
    bind(KeyChord::char('t'), Action::Later),
    // Marking a project as the one that matters most. A digit, which no name
    // is typed with here any more than a letter is, and the one that reads as
    // "first". It only flips a mark, and `1` again flips it back.
    bind(KeyChord::char('1'), Action::Priority),
    // Working on a project from another app. A letter, by the rule below: no
    // arrow says "I am in Studio Pro on this". `e` for elsewhere; it only
    // flips a mark, and `e` again flips it back.
    bind(KeyChord::char('e'), Action::Elsewhere),
    // Where the time went. A letter, by the rule below: no arrow asks it. `c`
    // for clock; it only opens a panel, so a mistyped one costs an Esc.
    bind(KeyChord::char('c'), Action::Time),
    // And the letter M2 adds. Pointing the app at a folder is the first thing
    // anyone does with it and there is no arrow for it, which is the rule
    // below. Forgetting a project and stopping the daemon are in the jump list
    // instead: both end whatever is running, and neither is undone by doing it
    // again, so they are worth having to read before choosing.
    bind(KeyChord::char('a'), Action::AddProject),
    // Putting the projects in the order you want them. A letter, by the rule
    // above: no arrow picks a project up. What happens next (arrows, Enter,
    // Esc) is a mode, handled in `route.rs` rather than bound here, because
    // those keys already mean something else.
    bind(KeyChord::char('m'), Action::Reorder),
    // The way out of a host terminal somebody else has confused. `Ctrl+L` is
    // what every shell, pager and editor has meant by "draw that again" for
    // forty years, it is one hand and two fingers, and it is bound to nothing
    // else here. It is in the map rather than hardwired like the hatch,
    // because while the pane has the keyboard it belongs to the child — which
    // is exactly what someone pressing it in a shell wants — and
    // `Alt+Left` first is the way to mean this app instead.
    //
    // An **overlay** is the other way round and does not get it (`route.rs`):
    // an overlay consumes every key it does not recognise, and the screen
    // somebody opens to find out what this key is must not be the screen where
    // it stops working. The difference is that a child is something the key is
    // genuinely useful *to*, and an overlay is only in the way.
    bind(KeyChord::ctrl(Key::Char('l')), Action::Redraw),
    // Esc is the only way out. `q` is a letter like any other, and letters are
    // reserved (Q5) — a fold-all key that quits by mistype is worse than one
    // more Esc.
    bind(KeyChord::plain(Key::Esc), Action::Quit),
];

#[derive(Clone, Debug)]
pub struct Keymap {
    bindings: Vec<Binding>,
}

impl Default for Keymap {
    fn default() -> Keymap {
        Keymap {
            bindings: DEFAULT.to_vec(),
        }
    }
}

/// A map of someone else's choosing — Q6's rebinding, and what lets a test
/// prove that the footer and the help screen follow the map rather than
/// remembering the defaults.
impl From<Vec<Binding>> for Keymap {
    fn from(bindings: Vec<Binding>) -> Keymap {
        Keymap { bindings }
    }
}

impl Keymap {
    /// An empty map, for a test that wants to prove routing rather than
    /// bindings.
    pub fn empty() -> Keymap {
        Keymap {
            bindings: Vec::new(),
        }
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    pub fn lookup(&self, chord: KeyChord) -> Option<Action> {
        self.bindings
            .iter()
            .find(|b| b.chord == chord)
            .map(|b| b.action)
    }

    /// Every chord bound to an action, in map order. This is what makes the
    /// footer and the help screen the same source of truth.
    pub fn chords_for(&self, action: Action) -> Vec<KeyChord> {
        self.bindings
            .iter()
            .filter(|b| b.action == action)
            .map(|b| b.chord)
            .collect()
    }
}
