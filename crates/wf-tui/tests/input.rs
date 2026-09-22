//! The input pipeline: normalise, route, look up (D5).
//!
//! One test per stage, because the bug this shape exists to prevent — a key
//! consumed twice, or consumed by the wrong thing — is invisible until the stage
//! order is asserted on its own.

mod harness;

use harness::App;

use ratatui::termina::event::{KeyCode, KeyEvent, KeyEventKind, Modifiers};

use wf_tui::input::chord::from_event;
use wf_tui::input::route::HATCH;
use wf_tui::model::Pane;
use wf_tui::term::LocalScreen;
use wf_tui::{Action, Effect, Key, KeyChord, Keymap, Mods};

fn press(code: KeyCode, mods: Modifiers) -> Option<KeyChord> {
    from_event(KeyEvent::new(code, mods))
}

// -- stage 1: normalisation ------------------------------------------------

#[test]
fn a_release_is_not_a_press() {
    // A terminal speaking the kitty protocol reports releases too. Unfiltered,
    // every binding fires twice and the tree jumps two rows per arrow.
    let mut event = KeyEvent::new(KeyCode::Down, Modifiers::NONE);
    event.kind = KeyEventKind::Release;
    assert_eq!(from_event(event), None);
    event.kind = KeyEventKind::Press;
    assert_eq!(from_event(event), Some(KeyChord::plain(Key::Down)));
}

#[test]
fn the_shift_bit_does_not_split_a_letter() {
    // Some terminals set SHIFT alongside the uppercase character and some do
    // not. The character already carries the case, so one chord comes out
    // either way — otherwise half the terminals would miss the binding.
    assert_eq!(
        press(KeyCode::Char('V'), Modifiers::SHIFT),
        Some(KeyChord::char('V'))
    );
    assert_eq!(
        press(KeyCode::Char('V'), Modifiers::NONE),
        Some(KeyChord::char('V'))
    );
}

#[test]
fn shift_survives_on_a_key_with_no_case() {
    // BackTab is Shift+Tab wearing a different name.
    assert_eq!(
        press(KeyCode::BackTab, Modifiers::NONE),
        Some(KeyChord::new(Key::Tab, Mods::SHIFT))
    );
}

#[test]
fn raw_mode_spellings_become_the_key_they_mean() {
    assert_eq!(
        press(KeyCode::Char('\r'), Modifiers::NONE),
        Some(KeyChord::plain(Key::Enter))
    );
    // A bare control byte is a Ctrl chord that lost its flag on the way in.
    assert_eq!(press(KeyCode::Char('\u{11}'), Modifiers::NONE), Some(HATCH));
}

#[test]
fn the_hatch_arrives_whichever_way_the_terminal_spells_it() {
    // termina decodes 0x11 as `q` with Ctrl held; a terminal may also hand
    // over the bare byte. Either way it has to be the hatch, or a locked pane
    // traps the keyboard.
    assert_eq!(press(KeyCode::Char('q'), Modifiers::CONTROL), Some(HATCH));
    assert_eq!(press(KeyCode::Char('\u{11}'), Modifiers::NONE), Some(HATCH));
}

#[test]
fn tab_and_enter_are_not_ctrl_letters() {
    // 0x09 and 0x0d are control bytes too; turning them into Ctrl+I and Ctrl+M
    // would take Tab and Enter away from everything downstream.
    assert_eq!(
        press(KeyCode::Char('\t'), Modifiers::NONE),
        Some(KeyChord::plain(Key::Tab))
    );
    assert_eq!(
        press(KeyCode::Char('\r'), Modifiers::NONE),
        Some(KeyChord::plain(Key::Enter))
    );
}

// -- stage 2: routing ------------------------------------------------------

#[test]
fn a_modifier_chord_is_not_the_bare_letter() {
    // The reason chords exist at all: without the modifier, Ctrl+V would arrive
    // as `v` and fold the whole tree.
    let mut app = App::new(90, 24);
    let before = app.model.tree.rows().len();
    app.feed(&[KeyChord::ctrl(Key::Char('v'))]);
    assert_eq!(app.model.tree.rows().len(), before, "Ctrl+V must not fold");
}

#[test]
fn a_locked_pane_gets_the_keys_before_the_tree_does() {
    let mut app = App::new(90, 24);
    app.model.pane = Some(Pane::new("sh", LocalScreen::new(80, 24)));
    app.model.pane_locked = true;
    let before = app.selected_label();

    app.feed(&[Key::Down, Key::Char('v')]);

    assert_eq!(app.selected_label(), before, "the tree must not move");
    assert_eq!(
        app.effects,
        vec![
            Effect::PaneWrite(b"\x1b[B".to_vec()),
            Effect::PaneWrite(b"v".to_vec()),
        ]
    );
}

#[test]
fn the_hatch_gets_the_keyboard_back_from_a_locked_pane() {
    let mut app = App::new(90, 24);
    app.model.pane_locked = true;

    app.feed(&[HATCH]);
    assert!(!app.model.pane_locked);

    // And the tree answers again.
    app.feed(&[Key::Down]);
    assert_eq!(app.selected_label(), "feat/tree-widget");
}

#[test]
fn an_unbound_chord_is_recorded_rather_than_beeped() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Char('j')]);
    assert_eq!(app.model.last_unhandled, Some(KeyChord::char('j')));
    assert!(app.effects.is_empty(), "nothing should have been asked for");
}

// -- stage 3: the action table ---------------------------------------------

#[test]
fn the_map_is_the_seven_bindings_and_nothing_else() {
    let keymap = Keymap::default();
    for (chord, action) in [
        (KeyChord::plain(Key::Down), Action::SelectNext),
        (KeyChord::plain(Key::Up), Action::SelectPrev),
        (KeyChord::plain(Key::Left), Action::Collapse),
        (KeyChord::plain(Key::Right), Action::Expand),
        (KeyChord::char('v'), Action::CollapseAll),
        (KeyChord::char('z'), Action::ExpandAll),
        (KeyChord::plain(Key::Enter), Action::Open),
        (KeyChord::char(' '), Action::Toggle),
        (KeyChord::plain(Key::Esc), Action::Quit),
    ] {
        assert_eq!(keymap.lookup(chord), Some(action), "{chord:?}");
    }
    // The letters the arrows already cover stay unspent (Q5).
    for letter in ['j', 'k', 'h', 'l', 'g', 'G', 'q'] {
        assert_eq!(keymap.lookup(KeyChord::char(letter)), None, "{letter}");
    }
}

#[test]
fn the_table_reads_backwards_for_the_help_it_generates() {
    let keymap = Keymap::default();
    assert_eq!(
        keymap.chords_for(Action::CollapseAll),
        vec![KeyChord::char('v')]
    );
    assert_eq!(keymap.chords_for(Action::Toggle), vec![KeyChord::char(' ')]);
    assert_eq!(Action::CollapseAll.label(), "fold all");
}

#[test]
fn an_empty_map_leaves_every_key_unhandled() {
    let mut app = App::new(90, 24);
    app.model.keymap = Keymap::empty();
    let before = app.selected_label();
    app.feed(&[Key::Down, Key::Esc]);
    assert_eq!(app.selected_label(), before);
    assert!(!app.quit_requested(), "not even Esc, if nothing is bound");
}
