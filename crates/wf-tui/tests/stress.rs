//! The hardening pass: the app under conditions nobody designs for.
//!
//! Every test here is a shape the app will meet and none of them is a feature.
//! A terminal two columns wide, a tree with two hundred rows in it, a window
//! dragged while a session is printing, a Windows path long enough to be a
//! paragraph, a session dumping megabytes — each of these has exactly one
//! acceptable behaviour, which is to carry on, and none of them was checked
//! before.
//!
//! What they are mostly looking for is the arithmetic that only goes wrong at
//! the edges: a `width - 4` that underflows at three columns, a slice taken
//! past the end of a list that just shrank, a viewport clamped against a height
//! of zero.

mod harness;

use harness::App;

use wf_tui::model::tree::TreeBuilder;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{harness as agent, Key, Model, MouseKind};

/// Sizes that have historically broken terminal UIs: no room at all, one line,
/// narrower than a border, narrower than the tree's minimum, and the awkward
/// width where the layout switches from two panes to one.
const AWKWARD: &[(u16, u16)] = &[
    (0, 0),
    (1, 1),
    (2, 1),
    (1, 24),
    (24, 1),
    (3, 3),
    (4, 4),
    (10, 3),
    (20, 6),
    (55, 10),
    (56, 10),
    (57, 10),
];

#[test]
fn every_awkward_size_draws() {
    for &(w, h) in AWKWARD {
        let mut app = App::new(80, 24);
        app.resize(w, h);
        // Then move around in it, because a frame that draws and a frame you
        // can use are different claims.
        app.feed(&[Key::Down, Key::Down, Key::Right, Key::Left, Key::Char('v')]);
    }
}

#[test]
fn every_awkward_size_draws_both_overlays() {
    for &(w, h) in AWKWARD {
        for key in [Key::Char('?'), Key::Char('/')] {
            let mut app = App::new(80, 24);
            app.feed(&[key]);
            app.resize(w, h);
            // An overlay centred in a space smaller than itself is where the
            // subtraction goes negative.
            app.feed(&[Key::Down, Key::Down, Key::Esc]);
        }
    }
}

#[test]
fn a_pane_survives_being_resized_while_it_is_printing() {
    let mut app = App::new(90, 24);
    app.model.pane = Some(harness::pane("busy"));
    app.draw();
    // A window drag is a resize per frame, and the child is printing through
    // all of them — which is the case the resize debounce exists for.
    for i in 0..40 {
        app.output(&format!("line {i}\r\n"));
        let width = 40 + (i as u16 % 50);
        app.resize(width, 10 + (i as u16 % 15));
    }
    app.resize(90, 24);
    assert!(app.shows("line 39"), "still printing:\n{}", app.dump());
}

#[test]
fn a_session_dumping_ten_megabytes_does_not_grow_the_app() {
    // M3.10's number, kept: ~128k lines of 80 columns is a little over 10MB
    // through the daemon's emulator. None of it is held here — the history is
    // the daemon's and this side keeps a screen's worth plus what it asked for
    // — which is the whole claim, and the only way to believe it is to push
    // that much through and still be usable at the end.
    let mut app = App::new(90, 24);
    app.model.pane = Some(harness::pane("firehose"));
    app.draw();
    for chunk in 0..128 {
        let mut burst = String::with_capacity(84_000);
        for line in 0..1_000 {
            burst.push_str(&format!(
                "{:-<78}
",
                format!("{chunk}:{line}")
            ));
        }
        app.output(&burst);
    }
    assert!(
        app.shows("127:999"),
        "the last line is on screen:
{}",
        app.dump()
    );
    // And the pane is still attached and usable rather than wedged.
    app.feed(&[Key::PageUp]);
    assert!(app.model.pane.as_ref().is_some_and(|p| p.is_scrolled()));
    app.feed(&[Key::Esc]);
    assert!(!app.quit_requested(), "Esc went back to live, not out");
}

fn big_tree(projects: usize, per_project: usize) -> Model {
    let mut b = TreeBuilder::new();
    let statuses = [
        agent::RUNNING,
        agent::FINISHED,
        agent::NEEDS_FEEDBACK,
        agent::FRESH,
    ];
    for p in 0..projects {
        let project = b.project(&format!("project-{p:02}"));
        let worktree = b.worktree(project, &format!("feat/branch-{p:02}"));
        for s in 0..per_project {
            b.session(
                worktree,
                &format!("session-{p:02}-{s:02}"),
                statuses[(p + s) % statuses.len()],
            );
        }
    }
    Model::new(b.build(), Theme::DARK, Caps::ASCII)
}

#[test]
fn two_hundred_rows_are_navigable() {
    // 20 projects × (1 worktree + 8 sessions) = 200 rows, on a terminal that
    // can show sixteen of them.
    let mut app = App::with_model(big_tree(20, 8), 90, 20);
    assert_eq!(app.model.tree.rows().len(), 200);

    // All the way down, one row at a time, and the selection keeps up.
    let downs = vec![Key::Down; 250];
    app.feed(&downs);
    assert_eq!(app.selected_label(), "session-19-07", "reached the bottom");
    assert!(app.shows("session-19-07"), "and it is on screen");

    let ups = vec![Key::Up; 250];
    app.feed(&ups);
    assert_eq!(app.selected_label(), "project-00", "and back to the top");
    assert_eq!(app.model.tree.scroll(), 0);
}

#[test]
fn a_two_hundred_row_tree_folds_and_unfolds_without_losing_the_cursor() {
    let mut app = App::with_model(big_tree(20, 8), 90, 20);
    app.feed(&vec![Key::Down; 150]);
    let deep = app.selected_label();

    app.feed(&[Key::Char('v')]);
    assert_eq!(app.model.tree.rows().len(), 20, "just the projects");
    assert!(
        app.shows(&app.selected_label()),
        "the cursor surfaced to something visible:\n{}",
        app.dump()
    );

    app.feed(&[Key::Char('z')]);
    assert_eq!(app.model.tree.rows().len(), 200);
    // Folding and unfolding is not a way to lose your place, but the cursor
    // does rise to the ancestor that swallowed it, so it is the project rather
    // than the session it started on.
    assert_ne!(deep, "", "sanity");
    assert!(app.shows(&app.selected_label()));
}

#[test]
fn jumping_into_a_two_hundred_row_tree_still_lands() {
    let mut app = App::with_model(big_tree(20, 8), 90, 20);
    app.feed(&[Key::Char('v')]);
    app.feed(&[Key::Char('/')]);
    for c in "session-17-05".chars() {
        app.feed(&[Key::Char(c)]);
    }
    app.feed(&[Key::Enter]);
    assert_eq!(app.selected_label(), "session-17-05");
    assert!(
        app.shows("session-17-05"),
        "unfolded and scrolled to:\n{}",
        app.dump()
    );
}

#[test]
fn the_wheel_over_a_long_list_stops_at_both_ends() {
    let mut app = App::with_model(big_tree(20, 8), 90, 20);
    let tree = app.report.tree_viewport.expect("the tree was drawn");
    let (col, row) = (tree.x + 1, tree.y + 1);

    for _ in 0..200 {
        app.mouse(MouseKind::WheelDown, col, row);
    }
    let bottom = app.model.tree.scroll();
    assert!(bottom > 0, "it scrolled");
    app.mouse(MouseKind::WheelDown, col, row);
    assert_eq!(app.model.tree.scroll(), bottom, "and stopped at the end");

    for _ in 0..200 {
        app.mouse(MouseKind::WheelUp, col, row);
    }
    assert_eq!(app.model.tree.scroll(), 0, "and at the start");
}

/// A real Windows path, at the length Windows actually produces: a deep
/// worktree under a user profile, well past the width of any tree pane.
const LONG_PATH: &str = "C:\\Users\\Josh\\Documents\\GitHub\\some-organisation\\a-repository-with-a-long-name\\.worktrees\\feature\\very-long-branch-name-from-a-ticket-title";

#[test]
fn a_path_longer_than_the_pane_is_cut_rather_than_wrapped() {
    let mut b = TreeBuilder::new();
    let project = b.project(LONG_PATH);
    b.session(project, LONG_PATH, agent::RUNNING);
    let app = App::with_model(Model::new(b.build(), Theme::DARK, Caps::ASCII), 90, 12);

    // Two rows, on two lines, inside the borders — not one row spilling over
    // the next.
    let rows: Vec<String> = app
        .screen()
        .into_iter()
        .filter(|l| l.contains("C:\\Users"))
        .collect();
    assert_eq!(rows.len(), 2, "one line each:\n{}", app.dump());
    for row in rows {
        assert!(
            row.chars().count() <= 90,
            "a row ran past the terminal: {row:?}"
        );
        assert!(row.contains('~'), "and said it was cut: {row:?}");
    }
}

#[test]
fn a_long_path_is_still_findable_by_its_tail() {
    let mut b = TreeBuilder::new();
    let project = b.project(LONG_PATH);
    b.session(project, LONG_PATH, agent::RUNNING);
    let mut app = App::with_model(Model::new(b.build(), Theme::DARK, Caps::ASCII), 90, 12);

    app.feed(&[Key::Char('/')]);
    for c in "ticket".chars() {
        app.feed(&[Key::Char(c)]);
    }
    assert!(
        app.overlay_shows("ticket-title"),
        "the end of the path is what you would type:\n{}",
        app.dump()
    );
}

#[test]
fn an_empty_tree_draws_and_answers_keys() {
    // The state the app starts in every time, before the daemon replies — and
    // the one where every index into `rows` is out of bounds.
    let mut app = App::with_model(
        Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII),
        90,
        24,
    );
    app.feed(&[
        Key::Down,
        Key::Up,
        Key::Left,
        Key::Right,
        Key::Enter,
        Key::Char(' '),
        Key::Char('v'),
        Key::Char('z'),
    ]);
    assert!(!app.quit_requested());

    app.feed(&[Key::Char('?')]);
    app.feed(&[Key::Esc]);
    app.feed(&[Key::Char('/')]);
    app.feed(&[Key::Enter]);
    assert!(app.model.overlays.is_empty(), "an empty list still closes");
}

#[test]
fn a_click_anywhere_on_the_screen_is_harmless() {
    // Every cell, including the borders, the footer and the empty space past
    // the last row — each of which is a different arm of the hit test.
    let mut app = App::with_model(big_tree(2, 2), 60, 16);
    for y in 0..16 {
        for x in 0..60 {
            app.mouse(MouseKind::Click, x, y);
        }
    }
    assert!(!app.quit_requested(), "no click quits the app");
}
