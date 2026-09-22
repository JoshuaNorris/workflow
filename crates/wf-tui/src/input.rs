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
    Home,
    End,
    PageUp,
    PageDown,
    Esc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    SelectNext,
    SelectPrev,
    SelectFirst,
    SelectLast,
    PageDown,
    PageUp,
    Collapse,
    Expand,
    Toggle,
    Quit,
}

pub fn action_for(key: Key) -> Option<Action> {
    let action = match key {
        Key::Char('j') | Key::Down => Action::SelectNext,
        Key::Char('k') | Key::Up => Action::SelectPrev,
        Key::Char('h') | Key::Left => Action::Collapse,
        Key::Char('l') | Key::Right => Action::Expand,
        Key::Enter | Key::Char(' ') => Action::Toggle,
        Key::Char('g') | Key::Home => Action::SelectFirst,
        Key::Char('G') | Key::End => Action::SelectLast,
        Key::PageDown => Action::PageDown,
        Key::PageUp => Action::PageUp,
        Key::Char('q') | Key::Esc => Action::Quit,
        _ => return None,
    };
    Some(action)
}
