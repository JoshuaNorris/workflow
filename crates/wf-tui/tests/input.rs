//! The input pipeline: normalise, route, look up (D5).
//!
//! One test per stage, because the bug this shape exists to prevent — a key
//! consumed twice, or consumed by the wrong thing — is invisible until the stage
//! order is asserted on its own.

mod harness;

use harness::App;

use ratatui::termina::event::{
    KeyCode, KeyEvent, KeyEventKind, Modifiers, MouseButton, MouseEvent, MouseEventKind,
};

use wf_tui::input::chord::{from_event, from_mouse};
use wf_tui::input::route::{HATCH, HATCH_ALSO};
use wf_tui::{Action, Effect, Key, KeyChord, Keymap, Mods, Mouse, MouseKind, Repaint};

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
fn alt_left_is_the_second_hatch_and_a_bare_nul_is_ctrl_space() {
    // Alt+Left is the escape sequence ESC [ 1 ; 3 D: Left with Alt held.
    assert_eq!(press(KeyCode::Left, Modifiers::ALT), Some(HATCH_ALSO));
    assert!(wf_tui::input::route::is_hatch(HATCH_ALSO));
    assert_ne!(HATCH, HATCH_ALSO);
    // A bare NUL must never be a panic or a letter: it is Ctrl+Space, which is
    // not a way out (Windows never delivers it) but must not be read wrongly.
    let ctrl_space = Some(KeyChord::ctrl(Key::Char(' ')));
    assert_eq!(press(KeyCode::Char(' '), Modifiers::CONTROL), ctrl_space);
    assert_eq!(press(KeyCode::Char('\0'), Modifiers::NONE), ctrl_space);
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

/// The mouse goes through the same boundary, and T25 is the field it grew:
/// what was held has to survive the translation or there is nothing for the
/// spelling to say. Note the deliberate asymmetry with a letter above — a
/// Shift+`v` drops its shift bit because the character carries the case, and a
/// Shift+click keeps it because a Shift+click is a different report.
#[test]
fn a_mouse_event_keeps_what_was_held() {
    let at = |mods| {
        from_mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 3,
            row: 4,
            modifiers: mods,
        })
    };
    assert_eq!(
        at(Modifiers::NONE),
        Some(Mouse::plain(MouseKind::Click, 3, 4))
    );
    assert_eq!(at(Modifiers::CONTROL).map(|m| m.mods), Some(Mods::CTRL));
    assert_eq!(at(Modifiers::SHIFT).map(|m| m.mods), Some(Mods::SHIFT));
    assert_eq!(
        at(Modifiers::CONTROL | Modifiers::ALT).map(|m| m.mods),
        Some(Mods {
            ctrl: true,
            alt: true,
            shift: false
        })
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
    app.model.pane = Some(harness::pane("sh"));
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
        (KeyChord::plain(Key::Right), Action::Open),
        (KeyChord::char('v'), Action::CollapseAll),
        (KeyChord::char('z'), Action::ExpandAll),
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
fn no_chord_is_bound_twice() {
    // `lookup` takes the first match, so a chord bound twice is a binding that
    // silently does nothing — and nothing else in the app would say so. This
    // is the check a new key has to get past.
    let keymap = Keymap::default();
    let mut seen: Vec<KeyChord> = Vec::new();
    for binding in keymap.bindings() {
        assert!(
            !seen.contains(&binding.chord),
            "{} is bound twice",
            binding.chord.name()
        );
        seen.push(binding.chord);
    }
}

#[test]
fn the_redraw_key_is_ctrl_l_and_the_bare_letter_is_still_free() {
    let keymap = Keymap::default();
    assert_eq!(
        keymap.lookup(KeyChord::ctrl(Key::Char('l'))),
        Some(Action::Redraw)
    );
    // Q5: `l` is a direction an arrow already covers, and a mistyped session
    // name must not redraw the world.
    assert_eq!(keymap.lookup(KeyChord::char('l')), None);
}

#[test]
fn the_redraw_key_asks_the_loop_for_a_repaint() {
    let mut app = App::new(90, 24);
    app.feed(&[KeyChord::ctrl(Key::Char('l'))]);
    assert!(
        app.effects.contains(&Effect::Repaint(Repaint::Everything)),
        "{:?}",
        app.effects
    );
}

#[test]
fn no_overlay_eats_the_redraw_key() {
    // An overlay consumes every key it does not recognise, so without a way
    // past them the escape hatch for a confused terminal stops working the
    // moment one is open — starting with the help screen, which is where
    // somebody goes to find out what that key is.
    for open_with in ['?', '/'] {
        let mut app = App::new(90, 30);
        app.feed(&[KeyChord::char(open_with)]);
        assert!(!app.model.overlays.is_empty(), "{open_with} opened one");

        app.feed(&[KeyChord::ctrl(Key::Char('l'))]);
        assert!(
            app.effects.contains(&Effect::Repaint(Repaint::Everything)),
            "{open_with}: {:?}",
            app.effects
        );
        assert!(
            !app.model.overlays.is_empty(),
            "{open_with}: and the overlay is still up — a redraw is not a close"
        );
    }
}

#[test]
fn a_locked_pane_keeps_ctrl_l_for_the_child() {
    // In a shell, Ctrl+L means "clear and redraw" to the shell. While the pane
    // has the keyboard that is whose key it is; Ctrl+Q first is how to mean
    // this app instead.
    let mut app = App::new(90, 24);
    app.model.pane = Some(harness::pane("sh"));
    app.model.pane_locked = true;
    app.feed(&[KeyChord::ctrl(Key::Char('l'))]);
    assert!(!app.effects.contains(&Effect::Repaint(Repaint::Everything)));
    assert_eq!(app.written(), b"\x0c", "the child got the form feed");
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
