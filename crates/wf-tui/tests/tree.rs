//! The app driven headlessly: feed it keys, read the screen back.
//!
//! This is the harness M3.2 formalises, arriving a milestone early because the
//! tree is the first thing with behaviour worth asserting. Nothing here touches
//! a terminal, and nothing here reaches past the public surface `main.rs` uses.

use ratatui::backend::TestBackend;
use ratatui::style::Color;
use ratatui::Terminal;

use wf_tui::model::status;
use wf_tui::model::tree::{NodeKind, TreeBuilder};
use wf_tui::theme::{Caps, Role, Theme};
use wf_tui::{handle_key, sample, view, Key, LayoutReport, Model};

struct App {
    model: Model,
    terminal: Terminal<TestBackend>,
}

impl App {
    fn new(width: u16, height: u16) -> App {
        App::with_model(
            Model::new(sample::tree(), Theme::DARK, Caps::ASCII),
            width,
            height,
        )
    }

    fn with_model(model: Model, width: u16, height: u16) -> App {
        let mut app = App {
            model,
            terminal: Terminal::new(TestBackend::new(width, height)).unwrap(),
        };
        app.draw();
        app
    }

    /// One frame, plus the layout application the real loop does after it.
    fn draw(&mut self) {
        let mut report = LayoutReport::default();
        let model = &self.model;
        self.terminal
            .draw(|frame| view(frame, model, &mut report))
            .unwrap();
        if self.model.apply_layout(&report) {
            let model = &self.model;
            self.terminal
                .draw(|frame| view(frame, model, &mut report))
                .unwrap();
        }
    }

    fn feed(&mut self, keys: &[Key]) -> &mut Self {
        for &key in keys {
            handle_key(&mut self.model, key);
        }
        self.draw();
        self
    }

    /// The screen as lines of text, trailing spaces trimmed.
    fn screen(&self) -> Vec<String> {
        let buffer = self.terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    fn line_containing(&self, needle: &str) -> String {
        self.screen()
            .into_iter()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line contains {needle:?} in:\n{}", self.dump()))
    }

    fn shows(&self, needle: &str) -> bool {
        self.screen().iter().any(|l| l.contains(needle))
    }

    /// Foreground colour of the first cell of the line containing `needle`,
    /// skipping the border and indentation.
    fn dot_color(&self, needle: &str) -> Color {
        let buffer = self.terminal.backend().buffer();
        let y = (0..buffer.area.height)
            .find(|&y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains(needle)
            })
            .unwrap_or_else(|| panic!("no line contains {needle:?} in:\n{}", self.dump()));
        let label_x = (0..buffer.area.width)
            .find(|&x| {
                (x..buffer.area.width)
                    .map(|i| buffer[(i, y)].symbol())
                    .collect::<String>()
                    .starts_with(needle)
            })
            .expect("label column");
        // `<dot><space><label>` — the dot is two columns left of the label.
        buffer[(label_x - 2, y)].fg
    }

    fn selected_label(&self) -> String {
        let row = &self.model.tree.rows()[self.model.tree.selected_index()];
        row.label.clone()
    }

    fn dump(&self) -> String {
        self.screen().join("\n")
    }
}

/// Enough Downs to reach the last row of any tree in these tests, and enough
/// Ups to get back. Walking is the only way there now that the jump keys are
/// gone, and it exercises the scroll on every step rather than in one leap.
fn to_bottom() -> Vec<Key> {
    vec![Key::Down; 64]
}

fn to_top() -> Vec<Key> {
    vec![Key::Up; 64]
}

// -- shape -----------------------------------------------------------------

#[test]
fn draws_three_levels_indented() {
    let app = App::new(90, 24);
    let project = app.line_containing("workflow");
    let worktree = app.line_containing("feat/tree-widget");
    let session = app.line_containing("m3.1 the tree");

    // Every row starts with the same pane border, and everything between it and
    // the label is ASCII, so the label's offset is the indent.
    let indent = |line: &str, label: &str| line.find(label).expect("label on the row");
    assert!(
        indent(&project, "workflow") < indent(&worktree, "feat/tree-widget"),
        "worktree should sit under its project:\n{}",
        app.dump()
    );
    assert!(
        indent(&worktree, "feat/tree-widget") < indent(&session, "m3.1 the tree"),
        "session should sit under its worktree:\n{}",
        app.dump()
    );
}

#[test]
fn a_project_without_worktrees_puts_its_sessions_one_level_down() {
    // Some projects run sessions in the repo's own working directory, so the
    // middle level is not always there and the tree is ragged.
    let app = App::new(90, 24);
    let rows = app.model.tree.rows();
    let titan = rows.iter().position(|r| r.label == "titan-time").unwrap();
    let session = rows
        .iter()
        .position(|r| r.label == "TT-671 approvals")
        .unwrap();

    assert_eq!(rows[titan].depth, 0);
    assert_eq!(rows[session].depth, 1);
    assert_eq!(rows[session].kind, NodeKind::Session);
}

// -- navigation ------------------------------------------------------------

#[test]
fn the_arrows_walk_the_visible_rows() {
    let mut app = App::new(90, 24);
    assert_eq!(app.selected_label(), "workflow");

    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "m3.1 the tree");

    app.feed(&[Key::Up]);
    assert_eq!(app.selected_label(), "feat/tree-widget");

    app.feed(&[Key::Down, Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "feat/palette");
}

#[test]
fn the_unbound_letters_do_nothing() {
    // `v` and `z` are spent deliberately; the letters the arrows already cover
    // are not, and `q` is no longer quit.
    let mut app = App::new(90, 24);
    let before = app.selected_label();
    for letter in ['j', 'k', 'h', 'l', 'g', 'G', 'q'] {
        app.feed(&[Key::Char(letter)]);
        assert_eq!(
            app.selected_label(),
            before,
            "{letter} should do nothing — it is not a binding"
        );
        assert!(!app.model.quit, "{letter} should not quit");
    }
}

#[test]
fn esc_is_the_only_way_out() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Char('q'), Key::Enter, Key::Down]);
    assert!(!app.model.quit);

    app.feed(&[Key::Esc]);
    assert!(app.model.quit);
}

#[test]
fn v_folds_everything_and_z_unfolds_it() {
    let mut app = App::new(90, 24);
    let everything = app.model.tree.rows().len();

    app.feed(&[Key::Char('v')]);
    let projects: Vec<String> = app
        .model
        .tree
        .rows()
        .iter()
        .map(|r| r.label.clone())
        .collect();
    assert_eq!(
        projects,
        vec!["workflow", "titan-time", "nebula (reference)"],
        "only the projects should be left:\n{}",
        app.dump()
    );

    app.feed(&[Key::Char('z')]);
    assert_eq!(app.model.tree.rows().len(), everything);
    assert!(app.shows("m3.1 the tree"));
}

#[test]
fn folding_everything_lands_the_cursor_on_the_project_it_was_under() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Down, Key::Down]); // m3.1 the tree, two levels down
    assert_eq!(app.selected_label(), "m3.1 the tree");

    app.feed(&[Key::Char('v')]);
    assert_eq!(
        app.selected_label(),
        "workflow",
        "the cursor should surface, not reset to the first row"
    );
}

#[test]
fn folding_everything_keeps_the_rolled_up_dots() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Char('v')]);
    assert_eq!(
        app.dot_color("workflow"),
        Theme::DARK.color(Role::Err),
        "a fully folded tree still has to say what wants you:\n{}",
        app.dump()
    );
}

#[test]
fn selection_stops_at_both_ends() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Up, Key::Up]);
    assert_eq!(app.selected_label(), "workflow");

    let last = app.model.tree.rows().last().unwrap().label.clone();
    app.feed(&to_bottom());
    assert_eq!(app.selected_label(), last);

    app.feed(&[Key::Down]);
    assert_eq!(app.selected_label(), last, "and it does not fall off");
}

#[test]
fn left_folds_then_steps_out_and_right_unfolds_then_steps_in() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Down]); // feat/tree-widget

    app.feed(&[Key::Left]);
    assert!(!app.shows("m3.1 the tree"), "fold should hide children");
    assert_eq!(app.selected_label(), "feat/tree-widget");

    // Already folded, so the second left steps out to the project.
    app.feed(&[Key::Left]);
    assert_eq!(app.selected_label(), "workflow");

    app.feed(&[Key::Right]);
    assert_eq!(
        app.selected_label(),
        "feat/tree-widget",
        "already open, so step in"
    );

    app.feed(&[Key::Right]);
    assert!(
        app.shows("m3.1 the tree"),
        "unfold should show children again"
    );
}

#[test]
fn folding_a_parent_keeps_the_selection_instead_of_losing_it() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Down, Key::Down]); // m3.1 the tree, a leaf
    assert_eq!(app.selected_label(), "m3.1 the tree");

    // Folding the project two levels up hides the selection entirely.
    app.feed(&[Key::Left, Key::Left, Key::Left]);
    assert_eq!(
        app.selected_label(),
        "workflow",
        "selection should surface to the ancestor that hid it, not reset to row 0"
    );
}

#[test]
fn enter_toggles() {
    let mut app = App::new(90, 24);
    app.feed(&[Key::Enter]);
    assert!(!app.shows("feat/tree-widget"));
    app.feed(&[Key::Enter]);
    assert!(app.shows("feat/tree-widget"));
}

// -- rollup ----------------------------------------------------------------

#[test]
fn a_parent_shows_the_most_urgent_status_beneath_it() {
    let mut b = TreeBuilder::new();
    let project = b.project("p");
    let worktree = b.worktree(project, "w");
    b.session(worktree, "quiet", status::FINISHED);
    b.session(worktree, "loud", status::NEEDS_FEEDBACK);
    b.session(worktree, "busy", status::RUNNING);
    let model = Model::new(b.build(), Theme::DARK, Caps::ASCII);

    let rows = model.tree.rows();
    assert_eq!(rows[0].status, Some(status::NEEDS_FEEDBACK));
    assert!(rows[0].rolled_up);
    assert_eq!(rows[1].status, Some(status::NEEDS_FEEDBACK));
    assert_eq!(rows[2].status, Some(status::FINISHED));
    assert!(!rows[2].rolled_up, "a session owns its own status");
}

#[test]
fn rollup_ranks_unread_finished_above_read() {
    let mut b = TreeBuilder::new();
    let project = b.project("p");
    b.session(project, "seen", status::FINISHED);
    b.session(project, "unseen", status::FINISHED_UNREAD);
    let model = Model::new(b.build(), Theme::DARK, Caps::ASCII);

    assert_eq!(model.tree.rows()[0].status, Some(status::FINISHED_UNREAD));
}

#[test]
fn rollup_survives_folding_and_the_dot_turns_red() {
    let mut app = App::new(90, 24);
    // Fold everything under the first project.
    app.feed(&[Key::Left]);

    assert!(
        !app.shows("m3.1 the tree"),
        "children hidden:\n{}",
        app.dump()
    );
    assert_eq!(
        app.dot_color("workflow"),
        Theme::DARK.color(Role::Err),
        "the folded project must still say that something under it needs feedback"
    );
}

#[test]
fn the_dot_is_the_status_glyph() {
    let app = App::new(90, 24);
    let line = app.line_containing("TT-702 exports");
    let ascii = status::kind(status::FRESH).glyph.ascii;
    assert!(
        line.contains(&format!("{ascii} TT-702 exports")),
        "expected the idle glyph on the row:\n{line}"
    );
}

// -- scrolling -------------------------------------------------------------

#[test]
fn the_list_scrolls_to_keep_the_selection_visible() {
    // Short enough that the sample tree cannot fit.
    let mut app = App::new(90, 10);
    assert!(app.model.tree.rows().len() > app.model.tree_height);
    assert_eq!(app.model.tree.scroll(), 0);

    app.feed(&to_bottom());
    let last = app.model.tree.rows().last().unwrap().label.clone();
    assert!(
        app.shows(&last),
        "the last row should be on screen after G:\n{}",
        app.dump()
    );
    assert!(app.model.tree.scroll() > 0);
    assert!(
        !app.shows("workflow"),
        "the top of the list should have scrolled off:\n{}",
        app.dump()
    );

    app.feed(&to_top());
    assert_eq!(app.model.tree.scroll(), 0);
    assert!(app.shows("workflow"));
}

#[test]
fn scroll_never_leaves_a_gap_under_a_list_that_could_fill_it() {
    let mut app = App::new(90, 10);
    app.feed(&to_bottom());
    let height = app.model.tree_height;
    let total = app.model.tree.rows().len();
    assert_eq!(app.model.tree.scroll(), total - height);

    // Unfolding is not needed; folding shortens the list, and the scroll has to
    // come back with it rather than stranding the view past the end.
    app.feed(&[Key::Left, Key::Left]);
    let total = app.model.tree.rows().len();
    assert!(app.model.tree.scroll() + height <= total.max(height));
}

#[test]
fn the_pane_says_how_many_rows_are_out_of_sight() {
    let mut app = App::new(90, 10);
    let hidden = app.model.tree.rows().len() - app.model.tree_height;
    assert!(
        app.shows(&format!("{hidden} below")),
        "expected an overflow count on the border:\n{}",
        app.dump()
    );

    app.feed(&to_bottom());
    assert!(
        app.shows(&format!("{hidden} above")),
        "and the other way round at the bottom:\n{}",
        app.dump()
    );
}

#[test]
fn a_label_too_long_for_the_pane_is_cut_with_an_ellipsis() {
    let mut b = TreeBuilder::new();
    let project = b.project("p");
    b.session(
        project,
        "a session name far wider than this pane",
        status::FRESH,
    );
    let app = App::with_model(Model::new(b.build(), Theme::DARK, Caps::ASCII), 60, 8);

    let line = app.line_containing("a session name");
    assert!(line.contains('~'), "expected an ellipsis:\n{line}");
    assert!(
        !line.contains("this pane"),
        "the tail should be gone, not wrapped:\n{line}"
    );
}

#[test]
fn the_footer_drops_whole_hints_rather_than_clipping_one() {
    let app = App::new(52, 12);
    let footer = app.screen().last().unwrap().clone();
    assert!(footer.chars().count() <= 52, "footer overflowed:\n{footer}");

    // Whatever survived must have survived whole: a key with no word after it
    // is a severed hint.
    for (keys, what) in [
        ("up/dn", "move"),
        ("lt/rt", "fold"),
        ("v/z", "fold all"),
        ("esc", "quit"),
    ] {
        if footer.contains(keys) {
            assert!(
                footer.contains(&format!("{keys} {what}")),
                "{keys:?} was kept without {what:?}:\n{footer}"
            );
        }
    }
}

#[test]
fn a_terminal_too_narrow_for_two_panes_gives_the_tree_all_of_it() {
    let app = App::new(40, 12);
    assert!(app.shows("workflow"));
    assert!(!app.shows("agent"), "no room for the pane:\n{}", app.dump());
}
