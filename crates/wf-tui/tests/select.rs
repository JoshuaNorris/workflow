//! Highlighting text in the pane with the mouse, and copying it.
//!
//! The harness plays the daemon, as in `scroll.rs`, so history dragged into
//! is what the daemon would really send.

mod harness;

use harness::{pane, App};
use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, Key, Model, MouseKind, WHEEL_LINES};

fn with_pane(width: u16, height: u16) -> App {
    let model = Model::new(sample::tree(), Theme::DARK, Caps::ASCII).with_pane(pane("pwsh"));
    App::with_model(model, width, height)
}

/// `count` lines reading `line-0`, `line-1`, …
fn numbered(count: usize) -> String {
    (0..count).map(|i| format!("line-{i}\r\n")).collect()
}

/// A plain shell with more history than fits, on its live screen, whose top
/// row reads `line-80`.
fn shell_with_history() -> App {
    let mut app = with_pane(100, 24);
    app.output(&numbered(100));
    app
}

/// Whether the pane's cell at `(col, row)` is drawn reversed.
fn highlighted(app: &App, col: u16, row: u16) -> bool {
    let inner = app.report.pane_viewport.unwrap();
    app.cell(inner.x + col, inner.y + row)
        .modifier
        .contains(ratatui::style::Modifier::REVERSED)
}

#[test]
fn a_drag_copies_what_it_crossed_when_the_button_comes_up() {
    let mut app = shell_with_history();
    app.drag_pane((0, 0), (5, 1));
    assert_eq!(app.copied(), ["line-80\nline-8"]);
}

#[test]
fn the_copy_stays_highlighted_and_says_so() {
    let mut app = shell_with_history();
    app.drag_pane((0, 0), (3, 0));
    assert!(highlighted(&app, 0, 0) && highlighted(&app, 3, 0));
    assert!(!highlighted(&app, 4, 0), "the end is where the pointer was");
    assert!(app.shows(" copied "), "{}", app.dump());
}

#[test]
fn a_key_or_a_click_puts_the_highlight_away() {
    let mut app = shell_with_history();
    app.drag_pane((0, 0), (3, 0));
    app.feed(&[Key::Down]);
    assert!(!highlighted(&app, 0, 0));
    assert!(!app.shows(" copied "));

    app.drag_pane((0, 0), (3, 0));
    app.click_pane(10, 10);
    assert!(!highlighted(&app, 0, 0));
    assert_eq!(app.copied().len(), 2, "a click copies nothing");
}

#[test]
fn a_drag_in_history_copies_history() {
    let mut app = shell_with_history();
    app.wheel_pane(true, 2);
    let back = 80 - 2 * WHEEL_LINES as usize;
    app.drag_pane((0, 0), (20, 0));
    assert_eq!(app.copied(), [format!("line-{back}")]);
    assert!(app.shows("lines back"), "and the view stayed where it was");
}

#[test]
fn dragging_past_the_top_scrolls_into_what_was_out_of_sight() {
    let mut app = shell_with_history();
    app.drag_pane((6, 1), (0, -1));
    assert_eq!(app.copied(), ["line-79\nline-80\nline-81"]);
}

#[test]
fn a_child_that_wants_the_mouse_still_hears_the_click_and_nothing_more() {
    let mut app = with_pane(100, 24);
    app.output("\x1b[?1000h\x1b[?1006hhello world");
    app.drag_pane((0, 0), (4, 0));
    assert_eq!(
        app.written(),
        b"\x1b[<0;1;1M\x1b[<0;1;1m",
        "the press, as a click, and no drag"
    );
    assert_eq!(app.copied(), ["hello"]);
}

#[test]
fn a_drag_that_ends_over_the_tree_still_copies() {
    let mut app = shell_with_history();
    let inner = app.report.pane_viewport.unwrap();
    let tree = app.report.tree_viewport.unwrap();
    app.mouse(MouseKind::Click, inner.x + 2, inner.y);
    app.mouse(MouseKind::Drag, tree.x + 1, inner.y);
    app.mouse(MouseKind::Release, tree.x + 1, inner.y);
    assert_eq!(
        app.copied(),
        ["lin"],
        "pinned to the pane's own first column"
    );
}

#[test]
fn a_press_and_release_in_place_copies_nothing() {
    let mut app = shell_with_history();
    app.click_pane(3, 3);
    assert!(app.copied().is_empty());
    assert!(!highlighted(&app, 3, 3));
}
