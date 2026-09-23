//! The overlay slot, driven by an overlay that exists only here.
//!
//! Help and jump have tests of their own. This file is about the *slot* — the
//! rules every overlay gets for free and none of them implements: the stack is
//! asked on every key, drawn on every frame, closed by Esc, by the hatch, and
//! by a click outside, and it gets pasted text as text.

mod harness;

use harness::App;

use ratatui::layout::Rect;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

use wf_tui::theme::{Caps, Role, Theme};
use wf_tui::{Effect, Key, KeyChord, MouseKind, Msg, Overlay, OverlayOutcome};

/// Consumes everything except Down, which it passes through so the fall-through
/// half of the chain can be asserted too.
struct Probe {
    keys: Vec<KeyChord>,
    pasted: Vec<String>,
}

impl Overlay for Probe {
    fn title(&self) -> &str {
        "probe"
    }

    fn on_key(&mut self, chord: KeyChord, fx: &mut Vec<Effect>) -> OverlayOutcome {
        self.keys.push(chord);
        match chord.key {
            Key::Down => OverlayOutcome::Pass,
            Key::Esc => OverlayOutcome::Close,
            Key::Char('!') => {
                fx.push(Effect::Quit);
                OverlayOutcome::Consumed
            }
            _ => OverlayOutcome::Consumed,
        }
    }

    fn on_paste(&mut self, text: &str, fx: &mut Vec<Effect>) -> OverlayOutcome {
        self.pasted.push(text.to_string());
        // A paste that finishes the overlay with an action, which no real one
        // does yet — the point is that the trait allows it and the paste path
        // settles it exactly as the key path would.
        match text {
            "!" => {
                fx.push(Effect::Quit);
                OverlayOutcome::Consumed
            }
            "jump" => OverlayOutcome::Act(wf_tui::Action::CollapseAll),
            "bye" => OverlayOutcome::Close,
            _ => OverlayOutcome::Consumed,
        }
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        Rect {
            x: screen.x + 2,
            y: screen.y + 2,
            width: screen.width.saturating_sub(4),
            height: 5,
        }
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, _caps: Caps) {
        frame.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(theme.style(Role::Accent))
            .title(" probe ");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(Paragraph::new("a probe overlay"), inner);
    }
}

fn open(app: &mut App) {
    app.model.overlays.push(Box::new(Probe {
        keys: Vec::new(),
        pasted: Vec::new(),
    }));
    app.draw();
}

#[test]
fn an_open_overlay_is_drawn_over_the_tree() {
    let mut app = App::new(90, 24);
    assert!(!app.shows("a probe overlay"));

    open(&mut app);
    assert!(
        app.shows("a probe overlay"),
        "the stack should be drawn:\n{}",
        app.dump()
    );
}

#[test]
fn the_overlay_takes_the_key_before_the_tree_sees_it() {
    let mut app = App::new(90, 24);
    open(&mut app);
    let before = app.model.tree.rows().len();

    // `v` would fold the whole tree if it reached the keymap. The screen cannot
    // answer this one — the overlay is drawn over the rows it would have hidden.
    app.feed(&[Key::Char('v')]);
    assert_eq!(app.model.tree.rows().len(), before, "the tree did not fold");
}

#[test]
fn a_passed_key_falls_through_to_the_tree() {
    let mut app = App::new(90, 24);
    open(&mut app);
    app.feed(&[Key::Down]);
    assert_eq!(
        app.selected_label(),
        "feat/tree-widget",
        "Pass means the rest of the chain still runs"
    );
}

#[test]
fn closing_pops_the_overlay_and_gives_the_tree_the_keyboard_back() {
    let mut app = App::new(90, 24);
    open(&mut app);

    app.feed(&[Key::Esc]);
    assert!(app.model.overlays.is_empty());
    assert!(!app.quit_requested(), "Esc closed the overlay, not the app");
    assert!(!app.shows("a probe overlay"));

    app.feed(&[Key::Char('v')]);
    assert!(!app.shows("m3.1 the tree"), "the tree answers again");
}

#[test]
fn an_overlay_asks_for_things_the_same_way_everything_else_does() {
    let mut app = App::new(90, 24);
    open(&mut app);
    app.feed(&[Key::Char('!')]);
    assert!(app.quit_requested());
}

#[test]
fn the_frame_reports_where_the_topmost_overlay_was_drawn() {
    let mut app = App::new(90, 24);
    assert!(app.report.overlay.is_none(), "nothing is open");
    open(&mut app);
    let area = app.report.overlay.expect("the overlay was measured");
    assert!(area.width > 0 && area.height > 0);
}

#[test]
fn a_click_outside_closes_it_and_a_click_inside_does_not() {
    let mut app = App::new(90, 24);
    open(&mut app);
    let area = app.report.overlay.expect("the overlay was measured");

    app.mouse(MouseKind::Click, area.x + 1, area.y + 1);
    assert_eq!(app.model.overlays.len(), 1, "a click inside stays put");

    // Bottom-right of the screen, which the probe's rect never covers.
    app.mouse(MouseKind::Click, 89, 22);
    assert!(app.model.overlays.is_empty(), "a click outside closes it");
}

#[test]
fn the_wheel_does_not_reach_the_tree_through_an_overlay() {
    let mut app = App::new(90, 24);
    open(&mut app);
    let before = app.model.tree.scroll();
    app.mouse(MouseKind::WheelDown, 89, 22);
    assert_eq!(
        app.model.tree.scroll(),
        before,
        "the list behind a modal does not move"
    );
    assert_eq!(
        app.model.overlays.len(),
        1,
        "and the wheel does not close it"
    );
}

#[test]
fn a_paste_reaches_the_overlay_as_text_not_as_keys() {
    let mut app = App::new(90, 24);
    open(&mut app);
    let rows = app.model.tree.rows().len();
    app.send(Msg::Paste("feat/palette".into()));
    // Replayed as keys, the `v` would have folded the tree behind it and the
    // `/` would have opened a second overlay on top of this one.
    assert_eq!(
        app.model.tree.rows().len(),
        rows,
        "the tree did not fold behind the modal"
    );
    assert_eq!(app.model.overlays.len(), 1, "and no key was acted on");
}

#[test]
fn a_paste_can_close_an_overlay_and_can_finish_it_with_an_action() {
    let mut app = App::new(90, 24);
    open(&mut app);
    app.send(Msg::Paste("bye".into()));
    app.draw();
    assert!(app.model.overlays.is_empty(), "Close from a paste pops it");

    open(&mut app);
    let rows = app.model.tree.rows().len();
    app.send(Msg::Paste("jump".into()));
    app.draw();
    assert!(app.model.overlays.is_empty(), "Act pops it too");
    assert!(
        app.model.tree.rows().len() < rows,
        "and the action it asked for actually ran"
    );
}

#[test]
fn the_hatch_closes_an_overlay_from_any_depth() {
    let mut app = App::new(90, 24);
    open(&mut app);
    open(&mut app);
    assert_eq!(app.model.overlays.len(), 2);

    app.feed(&[wf_tui::input::route::HATCH]);
    assert!(
        app.model.overlays.is_empty(),
        "the hatch closes everything, not one layer"
    );
}
