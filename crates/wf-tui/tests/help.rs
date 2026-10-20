//! The help overlay: accurate because it is generated, not typed.
//!
//! The assertions that matter here are the negative ones. Anyone can write a
//! help screen that lists the right keys today; what this file checks is that
//! it cannot list the wrong ones tomorrow — rebind something and help follows,
//! remove a binding and help forgets it.

mod harness;

use harness::App;

use wf_tui::input::keymap::Binding;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Action, Key, KeyChord, Keymap, Model};

fn open(app: &mut App) -> &mut App {
    app.feed(&[Key::Char('?')])
}

#[test]
fn question_mark_opens_it_and_esc_closes_it() {
    // Tall enough for the legend under the keys; on a shorter screen it is a
    // scroll away, which other tests here cover.
    let mut app = App::new(90, 32);
    assert!(!app.shows("what the dots mean"));

    open(&mut app);
    assert!(
        app.shows("what the dots mean"),
        "help should be up:\n{}",
        app.dump()
    );

    app.feed(&[Key::Esc]);
    assert!(app.model.overlays.is_empty());
    assert!(!app.quit_requested(), "Esc closed help, not the app");
}

#[test]
fn question_mark_again_closes_it_rather_than_stacking() {
    let mut app = App::new(90, 30);
    open(&mut app);
    app.feed(&[Key::Char('?')]);
    assert!(
        app.model.overlays.is_empty(),
        "the key that opened it is the key people try to close it with"
    );
}

#[test]
fn every_binding_in_the_map_is_listed() {
    let mut app = App::new(90, 40);
    let bindings: Vec<Binding> = app.model.keymap.bindings().to_vec();
    open(&mut app);
    for binding in &bindings {
        let name = binding.chord.name();
        assert!(
            app.shows(&name),
            "help should name the key {name:?}:\n{}",
            app.dump()
        );
        assert!(
            app.shows(binding.action.label()),
            "and say it {:?}:\n{}",
            binding.action.label(),
            app.dump()
        );
    }
}

#[test]
fn a_rebound_key_is_the_one_help_shows() {
    // The whole reason the table is read backwards. Bind fold-all to `x` and
    // nothing else, and help must say `x` and must not say `v`.
    let mut model = Model::new(wf_tui::sample::tree(), Theme::DARK, Caps::ASCII);
    model.keymap = Keymap::from(vec![
        Binding {
            chord: KeyChord::char('x'),
            action: Action::CollapseAll,
        },
        Binding {
            chord: KeyChord::char('?'),
            action: Action::Help,
        },
    ]);
    let mut app = App::with_model(model, 90, 30);
    open(&mut app);

    let line = app.line_containing("fold all");
    assert!(
        line.contains("x  fold all"),
        "help follows the map: {line:?}"
    );
    assert!(
        !line.contains("v  fold all") && !line.contains("v/z"),
        "and does not remember the old binding: {line:?}"
    );
}

#[test]
fn an_unbound_action_is_not_offered() {
    let mut model = Model::new(wf_tui::sample::tree(), Theme::DARK, Caps::ASCII);
    model.keymap = Keymap::from(vec![Binding {
        chord: KeyChord::char('?'),
        action: Action::Help,
    }]);
    let mut app = App::with_model(model, 90, 30);
    open(&mut app);
    assert!(
        !app.shows("fold all"),
        "nothing folds everything, so help must not say anything does:\n{}",
        app.dump()
    );
}

#[test]
fn the_hatch_is_listed_although_no_map_holds_it() {
    let mut app = App::new(90, 30);
    open(&mut app);
    assert!(
        app.shows("alt+left"),
        "the one key that can never be rebound is the one most worth knowing:\n{}",
        app.dump()
    );
}

#[test]
fn the_legend_uses_the_glyphs_the_rows_actually_draw() {
    // In ASCII, `needs you` is `!` and not the unicode dot — help asks the same
    // capability the tree does, so a conhost legend explains conhost glyphs.
    let mut app = App::new(90, 40);
    open(&mut app);
    let line = app.line_containing("needs you");
    assert!(line.contains('!'), "ascii glyph in the legend: {line:?}");
    assert!(!line.contains('●'), "and not the unicode one: {line:?}");
}

#[test]
fn a_short_terminal_scrolls_rather_than_losing_the_bottom() {
    let mut app = App::new(90, 12);
    open(&mut app);
    assert!(app.shows("keys"), "the top is showing:\n{}", app.dump());
    assert!(
        !app.shows("what the dots mean"),
        "and the bottom is not, on a 12-row terminal"
    );

    app.feed(&[Key::End]);
    // The last row rather than the heading above it: the help screen grows as
    // the app does, and the legend is long enough now that reaching the end
    // scrolls that heading off the top. What "the end" means is the last thing
    // on the list, which is the idlest status.
    assert!(app.shows("idle"), "End reaches the end:\n{}", app.dump());

    app.feed(&[Key::Home]);
    assert!(app.shows("keys"), "and Home comes back:\n{}", app.dump());
}

#[test]
fn growing_the_window_redraws_rather_than_leaving_a_gap() {
    // Scrolled to the end on a short terminal, then made tall enough to hold
    // everything: the clamp that pulls the scroll back happens after the frame,
    // so without a second frame the panel sits there with blank rows under the
    // legend until the next keypress.
    let mut app = App::new(90, 10);
    open(&mut app);
    app.feed(&[Key::End]);
    app.resize(90, 40);

    let rows = app.overlay_lines();
    let blanks = rows
        .iter()
        .rev()
        .skip(1)
        .take_while(|l| l.trim_matches([' ', '|']).is_empty())
        .count();
    assert_eq!(
        blanks,
        0,
        "help grew and kept its old scroll:
{}",
        rows.join(
            "
"
        )
    );
}

#[test]
fn the_mouse_rows_name_the_pane_and_the_key_that_takes_typing() {
    // The help screen is the app's only statement of what the mouse does, and
    // T2 gave the click a second surface. The warning matters more than the
    // list: a click into an unlocked pane moves the child's own cursor, so it
    // plainly worked — and the next key still goes to the tree, where an arrow
    // swaps the pane out from under the person who just clicked into it.
    let mut app = App::new(90, 30);
    open(&mut app);
    let click = app.line_containing("put the cursor in the pane");
    assert!(click.contains("click"), "{click:?}");
    assert!(
        app.shows("right first: a click alone does not send typing"),
        "the warning is missing:\n{}",
        app.dump()
    );
}

#[test]
fn the_mouse_warning_follows_a_rebound_open_key() {
    // Typed out, that sentence would go stale the moment Enter was rebound —
    // which is the one thing this whole file exists to make impossible.
    let mut model = Model::new(wf_tui::sample::tree(), Theme::DARK, Caps::ASCII);
    model.keymap = Keymap::from(vec![
        Binding {
            chord: KeyChord::char('g'),
            action: Action::Open,
        },
        Binding {
            chord: KeyChord::char('?'),
            action: Action::Help,
        },
    ]);
    let mut app = App::with_model(model, 90, 30);
    open(&mut app);
    assert!(
        app.shows("g first: a click alone does not send typing"),
        "the warning should name the key that is actually bound:\n{}",
        app.dump()
    );
}

#[test]
fn keys_meant_for_the_tree_do_not_reach_it_through_help() {
    let mut app = App::new(90, 30);
    let rows = app.model.tree.rows().len();
    open(&mut app);
    app.feed(&[Key::Char('v')]);
    assert_eq!(
        app.model.tree.rows().len(),
        rows,
        "reading the help screen must not fold the tree behind it"
    );
}
