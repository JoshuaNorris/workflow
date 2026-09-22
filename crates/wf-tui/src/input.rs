//! Keys in, actions out.
//!
//! `Key` is deliberately not a crossterm type. That is what keeps crossterm
//! named in `main.rs` alone (D1) and what lets the tests drive the app without a
//! terminal at all. M3.2 grows this into proper `KeyChord` normalisation, a
//! routing chain and an action table; at M3.1 it is a flat map, and `update`
//! already sees nothing but an `Action`, which is the part that has to be true
//! from the start.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Enter,
    Esc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    SelectNext,
    SelectPrev,
    Collapse,
    Expand,
    CollapseAll,
    ExpandAll,
    Toggle,
    Quit,
}

pub fn action_for(key: Key) -> Option<Action> {
    let action = match key {
        // Arrows for movement and folding; the vim letters stay unbound, because
        // bare letters are the scarce resource once typing into an agent is in
        // play (Q5) and the arrows already cover those four. `v` and `z` earn
        // theirs — fold-all and unfold-all have no arrow to hang off.
        Key::Down => Action::SelectNext,
        Key::Up => Action::SelectPrev,
        Key::Left => Action::Collapse,
        Key::Right => Action::Expand,
        Key::Char('v') => Action::CollapseAll,
        Key::Char('z') => Action::ExpandAll,
        Key::Enter | Key::Char(' ') => Action::Toggle,
        // Esc is the only way out. `q` is a letter like any other, and letters
        // are reserved (Q5) — a fold-all key that quits by mistype is worse than
        // one more Esc.
        Key::Esc => Action::Quit,
        _ => return None,
    };
    Some(action)
}
