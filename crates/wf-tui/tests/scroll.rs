//! Scrollback, the wheel and the click (M3.6).
//!
//! The harness plays the daemon: the child's output goes through the daemon's
//! own emulator, and every history request the pane makes is answered from it,
//! so what is scrolled back to is what the daemon would really send.

mod harness;

use harness::{pane, App};
use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, Key, KeyChord, Model, MouseKind, WHEEL_LINES};

fn with_pane(width: u16, height: u16) -> App {
    let model = Model::new(sample::tree(), Theme::DARK, Caps::ASCII).with_pane(pane("pwsh"));
    App::with_model(model, width, height)
}

/// `count` lines reading `line-0`, `line-1`, …
fn numbered(count: usize) -> String {
    (0..count).map(|i| format!("line-{i}\r\n")).collect()
}

/// The text of the pane's rows, trimmed, top to bottom.
fn pane_text(app: &App) -> Vec<String> {
    let inner = app.report.pane_viewport.expect("the pane was drawn");
    let screen = app.screen();
    screen[inner.y as usize..(inner.y + inner.height) as usize]
        .iter()
        .map(|l| {
            l.chars()
                .skip(inner.x as usize)
                .take(inner.width as usize)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

/// A shell that has printed 100 lines into a 21-row pane: `line-80` is at
/// the top of the live screen, under the cursor's empty line.
fn shell_with_history() -> App {
    let mut app = with_pane(100, 24);
    app.output(&numbered(100));
    assert_eq!(pane_text(&app)[0], "line-80", "the live screen to start");
    app
}

// -- the wheel over a plain shell ------------------------------------------

#[test]
fn the_wheel_scrolls_a_shell_back_through_its_history() {
    let mut app = shell_with_history();
    app.wheel_pane(true, 2);

    let back = 2 * WHEEL_LINES as usize;
    assert_eq!(pane_text(&app)[0], format!("line-{}", 80 - back));
    assert!(
        app.shows(&format!("^ {back} lines back")),
        "the border says how far:\n{}",
        app.dump()
    );
    assert_eq!(app.written(), b"", "the shell hears nothing of it");

    app.wheel_pane(false, 2);
    assert_eq!(pane_text(&app)[0], "line-80", "and back down to live");
    assert!(!app.shows("lines back"));
}

#[test]
fn the_view_stays_on_its_lines_while_output_arrives() {
    let mut app = shell_with_history();
    app.wheel_pane(true, 10);
    let before = pane_text(&app);

    app.output(&numbered(5));
    assert_eq!(pane_text(&app), before, "anchored to line numbers");
    assert!(app.shows("35 lines back"), "{}", app.dump());
}

#[test]
fn scrolling_stops_at_the_oldest_line() {
    let mut app = shell_with_history();
    app.wheel_pane(true, 100);
    assert_eq!(pane_text(&app)[0], "line-0");
}

#[test]
fn history_on_its_way_is_blank_and_asked_for_once() {
    let mut app = shell_with_history();
    app.hold_history();
    app.wheel_pane(true, 1);
    assert_eq!(pane_text(&app)[0], "", "not here yet");
    assert_eq!(app.history_asked(), 1);

    app.output("");
    app.wheel_pane(true, 1);
    assert_eq!(app.history_asked(), 1, "covered by the request in flight");
}

// -- getting back to live --------------------------------------------------

#[test]
fn typing_goes_back_to_the_live_screen() {
    let mut app = shell_with_history();
    app.model.pane_locked = true;
    app.wheel_pane(true, 3);
    assert!(app.shows("lines back"));

    app.feed(&[KeyChord::char('x')]);
    assert!(!app.shows("lines back"), "{}", app.dump());
    assert_eq!(pane_text(&app)[0], "line-80");
    assert_eq!(app.written(), b"x", "and the key still reaches the shell");
}

#[test]
fn esc_goes_back_to_live_before_it_quits() {
    let mut app = shell_with_history();
    app.wheel_pane(true, 1);
    assert!(app.line_containing("esc").contains("back to live"));

    app.feed(&[Key::Esc]);
    assert!(!app.quit_requested(), "Esc left history, not the app");
    assert!(!app.shows("lines back"));
    assert!(app.line_containing("esc").contains("quit"));

    app.feed(&[Key::Esc]);
    assert!(app.quit_requested());
}

#[test]
fn page_up_and_down_page_the_pane_from_the_tree() {
    let mut app = shell_with_history();
    let rows = app.report.pane_viewport.unwrap().height as usize;
    app.feed(&[Key::PageUp]);
    assert_eq!(pane_text(&app)[0], format!("line-{}", 80 - (rows - 1)));
    assert_eq!(app.selected_label(), "workflow", "the tree did not move");

    app.feed(&[Key::PageDown]);
    assert_eq!(pane_text(&app)[0], "line-80");
}

#[test]
fn page_up_belongs_to_the_child_once_it_has_the_keyboard() {
    let mut app = shell_with_history();
    app.model.pane_locked = true;
    app.feed(&[Key::PageUp]);
    assert!(!app.shows("lines back"));
    assert_eq!(app.written(), b"\x1b[5~");
}

// -- the wheel for full-screen programs ------------------------------------

#[test]
fn under_less_the_wheel_is_arrow_keys() {
    let mut app = with_pane(100, 24);
    // The alternate screen and application cursor keys, as less sets them.
    app.output("\x1b[?1049h\x1b[?1hpage one");
    app.wheel_pane(false, 1);
    assert_eq!(
        app.written(),
        b"\x1bOB".repeat(WHEEL_LINES as usize),
        "down arrows, in the spelling the child asked for"
    );
    assert!(!app.shows("lines back"), "nothing of ours scrolled");
}

#[test]
fn under_a_program_that_wants_the_mouse_the_wheel_is_reported_to_it() {
    let mut app = with_pane(100, 24);
    // What Claude Code asks for: the alternate screen and SGR mouse reports.
    app.output("\x1b[?1049h\x1b[?1000h\x1b[?1006hprompt");
    let inner = app.report.pane_viewport.unwrap();
    app.mouse(MouseKind::WheelUp, inner.x + 4, inner.y + 2);

    let report = b"\x1b[<64;5;3M".to_vec();
    assert_eq!(app.written(), report.repeat(WHEEL_LINES as usize));
    assert!(
        !app.written().starts_with(b"\x1b[A"),
        "no arrows: they would cycle Claude Code's prompt history"
    );
}

#[test]
fn a_program_that_wants_the_mouse_gets_it_on_the_primary_screen_too() {
    let mut app = with_pane(100, 24);
    app.output(&numbered(50));
    app.output("\x1b[?1000h\x1b[?1006h");
    app.wheel_pane(true, 1);
    assert!(app.written().starts_with(b"\x1b[<64;"));
    assert!(!app.shows("lines back"));
}

#[test]
fn switching_to_the_alternate_screen_leaves_history() {
    let mut app = shell_with_history();
    app.wheel_pane(true, 2);
    app.output("\x1b[?1049h\x1b[Hfull screen");
    assert!(!app.shows("lines back"));
    assert_eq!(pane_text(&app)[0], "full screen");
}

#[test]
fn an_exited_child_is_sent_nothing_but_its_history_still_scrolls() {
    let mut app = shell_with_history();
    app.output("\x1b[?1000h\x1b[?1006h");
    app.send(wf_tui::Msg::Daemon(wf_core::proto::Event::Exited {
        session: harness::SESSION,
        code: Some(0),
    }));
    app.wheel_pane(true, 1);
    assert_eq!(app.written(), b"");
    assert!(app.shows("lines back"));
}

// -- the tree --------------------------------------------------------------

#[test]
fn a_click_selects_the_row_under_it() {
    let mut app = with_pane(100, 24);
    let (x, y) = app.find("light theme");
    app.mouse(MouseKind::Click, x, y);
    assert_eq!(app.selected_label(), "light theme");
}

#[test]
fn a_click_below_the_last_row_selects_nothing_new() {
    let mut app = with_pane(100, 40);
    let tree = app.report.tree_viewport.unwrap();
    app.mouse(MouseKind::Click, tree.x + 2, tree.y + tree.height - 1);
    assert_eq!(app.selected_label(), "workflow");
}

#[test]
fn the_wheel_over_the_tree_scrolls_the_list() {
    // Short enough that the sample tree overflows.
    let mut app = with_pane(100, 10);
    let tree = app.report.tree_viewport.unwrap();
    let (x, y) = (tree.x + 2, tree.y + 1);
    assert_eq!(app.model.tree.scroll(), 0);

    app.mouse(MouseKind::WheelDown, x, y);
    assert_eq!(app.model.tree.scroll(), WHEEL_LINES as usize);
    let rows = app.model.tree.rows();
    let first = &rows[app.model.tree.scroll()].label;
    assert_eq!(
        &app.selected_label(),
        first,
        "the selection came along rather than dragging the list back"
    );
    assert_eq!(app.written(), b"", "and the pane heard nothing");

    app.mouse(MouseKind::WheelUp, x, y);
    assert_eq!(app.model.tree.scroll(), 0);
}
