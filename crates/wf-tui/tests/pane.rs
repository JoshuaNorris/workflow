//! The agent pane: a screen drawn beside the tree, at the size it was measured,
//! with the emulator's widths trusted.
//!
//! No daemon runs here — the harness plays its part, putting the child's bytes
//! through the daemon's own emulator and sending the frames that come out.
//! `tests/link.rs` is the one that starts a real daemon.

mod harness;

use std::num::NonZeroU16;

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier};
use ratatui::widgets::Widget;

use harness::{pane, remote, App, SESSION};
use wf_core::proto::Event;
use wf_tui::msg::LinkEvent;
use wf_tui::term::{ScreenView, ScreenWidget};
use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, Key, Model, Msg};

fn with_pane(width: u16, height: u16) -> App {
    let model = Model::new(sample::tree(), Theme::DARK, Caps::ASCII).with_pane(pane("pwsh"));
    App::with_model(model, width, height)
}

fn exited(code: Option<i32>) -> Msg {
    Msg::Daemon(Event::Exited {
        session: SESSION,
        code,
    })
}

fn pane_origin(app: &App) -> (u16, u16) {
    let inner = app.report.pane_viewport.expect("the pane was drawn");
    (inner.x, inner.y)
}

// -- beside the tree -------------------------------------------------------

#[test]
fn output_appears_in_the_pane_and_the_tree_is_still_there() {
    let mut app = with_pane(100, 24);
    app.output("hello from the shell\r\n");

    let (x, y) = app.find("hello from the shell");
    assert_eq!((x, y), pane_origin(&app), "top-left of the pane");
    assert!(
        app.shows("workflow"),
        "the tree still draws:\n{}",
        app.dump()
    );
    assert!(app.shows(" pwsh "), "the border names the session");
}

#[test]
fn the_tree_still_navigates_with_a_pane_attached() {
    let mut app = with_pane(100, 24);
    app.output("PS C:\\> ");
    app.feed(&[Key::Down]);
    assert_eq!(app.selected_label(), "feat/tree-widget");
}

// -- size ------------------------------------------------------------------

#[test]
fn the_screen_takes_the_size_the_frame_measured() {
    let mut app = with_pane(100, 24);
    let inner = app.report.pane_viewport.unwrap();
    let pane = app.model.pane.as_ref().unwrap();
    assert_eq!(pane.size(), (inner.width, inner.height));

    app.resize(140, 40);
    let inner = app.report.pane_viewport.unwrap();
    let pane = app.model.pane.as_ref().unwrap();
    assert_eq!(
        pane.size(),
        (inner.width, inner.height),
        "and follows the window when it changes"
    );
}

#[test]
fn what_the_shell_printed_survives_a_resize() {
    let mut app = with_pane(100, 24);
    app.output("still here\r\n");
    app.resize(120, 30);
    assert!(app.shows("still here"), "{}", app.dump());
}

// -- width -----------------------------------------------------------------

#[test]
fn a_wide_character_takes_two_columns_and_ratatui_is_told_so() {
    // Straight into a buffer rather than through the backend: the backend only
    // ever sees what the diff sends, and the point of `ForcedWidth(2)` is that
    // the diff *skips* the continuation cell.
    let screen = remote(10, 1, "日本x");
    let area = Rect::new(0, 0, 10, 1);
    let mut buf = Buffer::empty(area);
    ScreenWidget::new(&screen).render(area, &mut buf);

    assert_eq!(buf[(0, 0)].symbol(), "日");
    assert_eq!(
        buf[(0, 0)].diff_option,
        CellDiffOption::ForcedWidth(NonZeroU16::new(2).unwrap()),
        "the emulator's width, not a re-measurement"
    );
    assert_eq!(
        buf[(1, 0)].symbol(),
        "",
        "the continuation cell is empty, not a space"
    );
    assert_eq!(buf[(2, 0)].symbol(), "本");
    assert_eq!(buf[(4, 0)].symbol(), "x", "and the next cell lines up");
}

#[test]
fn a_wide_character_lines_up_on_the_real_screen() {
    let mut app = with_pane(100, 24);
    app.output("日本x");
    let (px, py) = pane_origin(&app);
    assert_eq!(app.cell(px, py).symbol(), "日");
    assert_eq!(app.find("x"), (px + 4, py));
}

#[test]
fn a_wide_character_cut_by_the_edge_becomes_a_space() {
    let screen = remote(10, 1, "abc日");
    let area = Rect::new(0, 0, 4, 1);
    let mut buf = Buffer::empty(area);
    ScreenWidget::new(&screen).render(area, &mut buf);
    assert_eq!(buf[(3, 0)].symbol(), " ", "half a glyph is not drawable");
}

#[test]
fn narrow_cells_have_their_width_forced_too() {
    // An ambiguous-width character is where `unicode-width` and a terminal can
    // disagree; forcing every cell means ratatui never gets a vote.
    let mut app = with_pane(100, 24);
    app.output("a");
    let (px, py) = pane_origin(&app);
    assert_eq!(
        app.cell(px, py).diff_option,
        CellDiffOption::ForcedWidth(NonZeroU16::new(1).unwrap())
    );
}

// -- style -----------------------------------------------------------------

#[test]
fn colours_come_through_as_the_palette_the_child_named() {
    let mut app = with_pane(100, 24);
    app.output("\x1b[31mred\x1b[0m \x1b[38;2;1;2;3mrgb\x1b[0m");
    let (x, y) = app.find("red");
    assert_eq!(app.cell(x, y).fg, Color::Indexed(1));
    let (x, y) = app.find("rgb");
    assert_eq!(app.cell(x, y).fg, Color::Rgb(1, 2, 3));
}

// -- cursor ----------------------------------------------------------------

#[test]
fn the_cursor_is_painted_but_the_real_one_waits_for_the_lock() {
    let mut app = with_pane(100, 24);
    app.output("ab");
    let (px, py) = pane_origin(&app);

    let under = app.cell(px + 2, py);
    assert!(
        under.modifier.contains(Modifier::REVERSED),
        "the cursor cell is reversed"
    );
    assert_eq!(
        app.report.cursor, None,
        "no host cursor while the tree has the keyboard"
    );

    app.model.pane_locked = true;
    app.draw();
    assert_eq!(app.report.cursor, Some(Position::new(px + 2, py)));
}

#[test]
fn a_hidden_cursor_is_not_painted() {
    let mut app = with_pane(100, 24);
    app.output("ab\x1b[?25l");
    let (px, py) = pane_origin(&app);
    assert!(!app.cell(px + 2, py).modifier.contains(Modifier::REVERSED));
}

// -- the child's questions -------------------------------------------------

#[test]
fn the_pane_answers_nothing_itself() {
    // ConPTY's cursor query is answered by the daemon, next to the PTY, whether
    // or not anyone is watching (L1 D3). A pane that also answered would send
    // the child a second reply it never asked for.
    let mut app = with_pane(100, 24);
    app.output("ab\x1b[6n");
    assert!(app.effects.is_empty(), "{:?}", app.effects);
}

#[test]
fn ordinary_output_asks_for_nothing() {
    let mut app = with_pane(100, 24);
    app.output("just text\r\n");
    assert!(app.effects.is_empty(), "{:?}", app.effects);
}

// -- exit ------------------------------------------------------------------

#[test]
fn an_exited_shell_says_so_and_keeps_its_last_screen() {
    let mut app = with_pane(100, 24);
    app.output("goodbye");
    app.send(exited(Some(3)));
    app.draw();

    assert!(app.shows("exited with code 3"), "{}", app.dump());
    assert!(app.shows("goodbye"), "the last thing it printed stays");
    let (px, py) = pane_origin(&app);
    assert!(
        !app.cell(px + 7, py).modifier.contains(Modifier::REVERSED),
        "no cursor in a pane nothing can type into"
    );
}

#[test]
fn an_exit_releases_a_locked_pane() {
    let mut app = with_pane(100, 24);
    app.model.pane_locked = true;
    app.send(exited(None));
    assert!(!app.model.pane_locked);
}

#[test]
fn without_a_pane_the_space_says_what_it_is_waiting_for() {
    let mut app = App::new(100, 24);
    assert!(app.shows("connecting to the daemon"), "{}", app.dump());
    assert!(app.report.pane_viewport.is_some(), "and is still measured");

    app.send(Msg::Link(LinkEvent::Up));
    app.draw();
    assert!(app.shows("nothing attached"), "{}", app.dump());

    app.send(Msg::Link(LinkEvent::Down("not running".into())));
    app.draw();
    assert!(app.shows("daemon: not running"), "{}", app.dump());
    assert!(app.shows("retrying"), "and that it is still trying");
    // And not a word about starting one by hand: the app does that itself now
    // (M2.1), and this panel is also what shows while it is doing it.
    assert!(!app.shows("cargo daemon"), "{}", app.dump());

    app.send(Msg::Link(LinkEvent::Down(
        "starting the background process (123)".into(),
    )));
    app.draw();
    assert!(
        app.shows("starting the background process"),
        "{}",
        app.dump()
    );
}

// -- the screen seam itself ------------------------------------------------

#[test]
fn the_live_grid_is_numbered_after_the_lines_above_it() {
    // "one" has scrolled off: it is line 0, and the live grid starts at 1.
    let screen = remote(10, 3, "one\r\ntwo\r\nthree\r\nfour");
    assert_eq!((screen.oldest(), screen.live_top()), (0, 1));

    let text = |line: u64| -> String {
        screen
            .row(line)
            .unwrap()
            .map(|c| c.ch)
            .collect::<String>()
            .trim_end()
            .to_string()
    };
    assert_eq!(text(1), "two");
    assert_eq!(text(3), "four");
    assert!(screen.row(0).is_none(), "history is fetched, not sent");
    assert!(screen.row(4).is_none(), "and nothing is past the grid");
}
