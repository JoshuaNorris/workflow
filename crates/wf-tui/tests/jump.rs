//! The jump list: reach any session by typing part of its name.
//!
//! The scoring itself is unit-tested next to it in `overlay/fuzzy.rs`. What is
//! tested here is the thing the app has to get right around it — that arriving
//! somewhere actually arrives: the cursor moves, the folds that were hiding the
//! row open, and the pane follows, exactly as if you had walked there.

mod harness;

use harness::App;

use wf_tui::model::tree::TreeBuilder;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Key, KeyChord, Model, Mods, Msg};

fn open(app: &mut App) -> &mut App {
    app.feed(&[Key::Char('/')])
}

fn type_in<'a>(app: &'a mut App, text: &str) -> &'a mut App {
    let keys: Vec<KeyChord> = text.chars().map(KeyChord::char).collect();
    app.feed(&keys)
}

#[test]
fn slash_opens_it_and_esc_closes_it() {
    let mut app = App::new(90, 24);
    open(&mut app);
    assert_eq!(app.model.overlays.len(), 1);

    app.feed(&[Key::Esc]);
    assert!(app.model.overlays.is_empty());
    assert!(!app.quit_requested(), "Esc closed the list, not the app");
}

#[test]
fn typing_narrows_the_list() {
    let mut app = App::new(90, 24);
    open(&mut app);
    assert!(
        app.overlay_shows("plan review"),
        "everything, before you type"
    );

    type_in(&mut app, "tool");
    assert!(
        app.overlay_shows("toolchain notes"),
        "the match is offered:\n{}",
        app.dump()
    );
    assert!(
        !app.overlay_shows("plan review"),
        "and the rest is gone:\n{}",
        app.dump()
    );
}

#[test]
fn enter_moves_the_cursor_to_the_chosen_session() {
    let mut app = App::new(90, 24);
    assert_eq!(app.selected_label(), "workflow");

    open(&mut app);
    type_in(&mut app, "pacing");
    app.feed(&[Key::Enter]);

    assert!(app.model.overlays.is_empty(), "the list closed");
    assert_eq!(app.selected_label(), "pacing notes");
}

#[test]
fn it_unfolds_whatever_was_hiding_the_row() {
    let mut app = App::new(90, 24);
    // `v` folds everything, so nothing but the projects is reachable by arrow.
    app.feed(&[Key::Char('v')]);
    assert!(!app.shows("pacing notes"), "folded away:\n{}", app.dump());

    open(&mut app);
    type_in(&mut app, "pacing");
    app.feed(&[Key::Enter]);

    assert_eq!(app.selected_label(), "pacing notes");
    assert!(
        app.shows("pacing notes"),
        "arriving somewhere you cannot see is not arriving:\n{}",
        app.dump()
    );
}

#[test]
fn it_scrolls_the_list_so_the_arrival_is_on_screen() {
    // Twelve rows of viewport, forty sessions: the one jumped to is far below
    // the fold and the tree has to scroll to it.
    let mut b = TreeBuilder::new();
    let project = b.project("big");
    for i in 0..40 {
        b.session(project, &format!("session-{i:02}"), wf_tui::harness::FRESH);
    }
    let mut app = App::with_model(Model::new(b.build(), Theme::DARK, Caps::ASCII), 90, 16);

    open(&mut app);
    type_in(&mut app, "session-37");
    app.feed(&[Key::Enter]);

    assert_eq!(app.selected_label(), "session-37");
    assert!(
        app.shows("session-37"),
        "the tree scrolled to it:\n{}",
        app.dump()
    );
}

#[test]
fn the_arrows_move_the_cursor_through_the_matches() {
    let mut app = App::new(90, 24);
    open(&mut app);
    // Two sessions live under a worktree called `main`, in two projects.
    type_in(&mut app, "main");
    app.feed(&[Key::Down]);
    app.feed(&[Key::Enter]);
    assert_ne!(
        app.selected_label(),
        "workflow",
        "Down then Enter picked the second match, not the first"
    );
}

#[test]
fn backspace_widens_it_again() {
    let mut app = App::new(90, 24);
    open(&mut app);
    type_in(&mut app, "tool");
    assert!(!app.overlay_shows("plan review"));

    app.feed(&[
        Key::Backspace,
        Key::Backspace,
        Key::Backspace,
        Key::Backspace,
    ]);
    assert!(
        app.overlay_shows("plan review"),
        "an empty query is every session again:\n{}",
        app.dump()
    );
}

#[test]
fn ctrl_u_clears_the_whole_query() {
    let mut app = App::new(90, 24);
    open(&mut app);
    type_in(&mut app, "tool");
    app.feed(&[KeyChord::new(Key::Char('u'), Mods::CTRL)]);
    assert!(
        app.overlay_shows("plan review"),
        "the line was cleared:\n{}",
        app.dump()
    );
}

#[test]
fn a_query_that_matches_nothing_says_so_and_does_not_trap_you() {
    let mut app = App::new(90, 24);
    open(&mut app);
    type_in(&mut app, "zzzzz");
    assert!(app.shows("no match"), "it says so:\n{}", app.dump());

    app.feed(&[Key::Enter]);
    assert!(
        app.model.overlays.is_empty(),
        "and Enter still closes it rather than doing nothing forever"
    );
    assert_eq!(app.selected_label(), "workflow", "the cursor stayed put");
}

#[test]
fn a_pasted_name_goes_into_the_filter() {
    let mut app = App::new(90, 24);
    open(&mut app);
    app.send(Msg::Paste("toolchain".into()));
    app.draw();
    assert!(
        app.overlay_shows("toolchain notes"),
        "the paste filtered rather than firing keys:\n{}",
        app.dump()
    );
}

#[test]
fn the_list_shows_where_each_session_lives() {
    let mut app = App::new(90, 24);
    open(&mut app);
    // Two worktrees are called `main`; the project in front is what tells the
    // sessions under them apart.
    type_in(&mut app, "plan review");
    assert!(
        app.overlay_shows("workflow/main/plan review"),
        "the row carries its ancestry:\n{}",
        app.dump()
    );
}

#[test]
fn typing_a_project_name_narrows_to_its_sessions() {
    let mut app = App::new(90, 24);
    open(&mut app);
    type_in(&mut app, "titan");
    assert!(app.overlay_shows("TT-671 approvals"), "{}", app.dump());
    assert!(
        !app.overlay_shows("plan review"),
        "and nothing from elsewhere:\n{}",
        app.dump()
    );
}

#[test]
fn projects_and_worktrees_are_not_offered() {
    let mut app = App::new(90, 24);
    open(&mut app);
    type_in(&mut app, "palette");
    // `feat/palette` is a worktree. It is not somewhere you jump to — the
    // session under it is.
    assert!(
        app.overlay_shows("light theme"),
        "the session under it is offered:\n{}",
        app.dump()
    );
    let line = app.overlay_line("light theme");
    assert!(
        line.contains("feat/palette/light theme"),
        "as a path, not as a row of its own: {line:?}"
    );
    let rows = app.overlay_lines();
    assert!(
        !rows
            .iter()
            .any(|l| l.trim_matches([' ', '>', '│']) == "workflow/feat/palette"),
        "the worktree itself is not a row:\n{}",
        rows.join("\n")
    );
}

/// Forty sessions, so the list is always longer than the panel.
fn crowded(width: u16, height: u16) -> App {
    let mut b = TreeBuilder::new();
    let project = b.project("big");
    for i in 0..40 {
        b.session(project, &format!("session-{i:03}"), wf_tui::harness::FRESH);
    }
    App::with_model(
        Model::new(b.build(), Theme::DARK, Caps::ASCII),
        width,
        height,
    )
}

/// The row the caret is on, out of the panel. The prompt line starts with `/`,
/// so a leading `>` is the selection and nothing else.
fn caret_row(app: &App) -> Option<String> {
    app.overlay_lines()
        .into_iter()
        .find(|l| l.trim_start_matches('|').starts_with("> "))
}

#[test]
fn shrinking_the_panel_keeps_the_cursor_on_a_row_you_can_see() {
    // The cursor used to be clamped against the number of matches and the
    // scroll against the panel height, with nothing reconciling the two — so
    // a smaller window stranded the caret below the last visible row and
    // Enter went somewhere off screen.
    let mut app = crowded(90, 30);
    open(&mut app);
    app.feed(&[Key::Down; 11]);
    assert!(
        caret_row(&app).is_some(),
        "the caret is showing to begin with"
    );

    app.resize(90, 12);
    let caret = caret_row(&app).unwrap_or_else(|| {
        panic!(
            "the caret went off the bottom of the panel:
{}",
            app.overlay_lines().join(
                "
"
            )
        )
    });

    // And Enter goes where the caret says it will.
    app.feed(&[Key::Enter]);
    assert!(
        caret.contains(&app.selected_label()),
        "Enter jumped to {:?}, but the caret was on {caret:?}",
        app.selected_label()
    );
}

#[test]
fn paging_before_the_first_frame_does_not_outrun_the_panel() {
    // `/` and Page Down can arrive between two frames, so the first Page Down
    // may be answered before anything has been measured. Guessing a tall panel
    // there moved the cursor further than the panel could ever show.
    let mut app = crowded(90, 12);
    app.send(wf_tui::Msg::Key(Key::Char('/').into()));
    app.send(wf_tui::Msg::Key(Key::PageDown.into()));
    app.draw();
    assert!(
        caret_row(&app).is_some(),
        "the caret must be on a visible row on the very first frame:
{}",
        app.overlay_lines().join(
            "
"
        )
    );
}

#[test]
fn growing_the_window_redraws_rather_than_leaving_a_gap() {
    // A resize changes how much room the panel has, which can move its scroll.
    // The frame already drawn is then wrong, and nothing but another frame
    // fixes it — so `measured` has to say that it moved something.
    let mut app = crowded(90, 14);
    open(&mut app);
    app.feed(&[Key::Down; 39]);
    app.resize(90, 30);

    let rows = app.overlay_lines();
    let blanks = rows
        .iter()
        .skip(2)
        .rev()
        .skip(1)
        .take_while(|l| l.trim_matches([' ', '|']).is_empty())
        .count();
    assert_eq!(
        blanks,
        0,
        "the panel grew and kept its old scroll:
{}",
        rows.join(
            "
"
        )
    );
}

#[test]
fn a_session_that_went_away_while_the_list_was_open_is_not_an_error() {
    let mut app = App::new(90, 24);
    open(&mut app);
    type_in(&mut app, "pacing");
    // The whole tree is replaced under it — the snapshot's keys are gone.
    let mut b = TreeBuilder::new();
    let project = b.project("something else");
    b.session(project, "a new session", wf_tui::harness::FRESH);
    app.model.tree = b.build();

    app.feed(&[Key::Enter]);
    assert!(app.model.overlays.is_empty(), "it closed");
    assert_eq!(
        app.selected_label(),
        "something else",
        "and left the cursor where it was rather than guessing"
    );
}
