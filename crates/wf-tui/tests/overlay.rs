//! The overlay slot, driven by an overlay that exists only here.
//!
//! M3.7 builds the real ones. The point of this file is that the stack is asked
//! on every key and drawn on every frame *now*, so M3.7 adds a file rather than
//! discovering that the seam was never wired up.

mod harness;

use harness::App;

use ratatui::layout::Rect;
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

use wf_tui::theme::{Role, Theme};
use wf_tui::{Effect, Key, KeyChord, Overlay, OverlayOutcome};

/// Consumes everything except Down, which it passes through so the fall-through
/// half of the chain can be asserted too.
struct Probe {
    keys: Vec<KeyChord>,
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

    fn size_hint(&self, screen: Rect) -> Rect {
        Rect {
            x: screen.x + 2,
            y: screen.y + 2,
            width: screen.width.saturating_sub(4),
            height: 5,
        }
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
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
    app.model
        .overlays
        .push(Box::new(Probe { keys: Vec::new() }));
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
