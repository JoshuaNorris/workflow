//! Pointing the app at a folder, taking one off the list, and stopping the
//! background process — driven through the app, as a person would.
//!
//! The wording is under test here as much as the requests are, because the app
//! now has two verbs a hurried person could confuse: one takes a row off a
//! list, the other deletes a checkout. If the panel in front of them stops
//! saying which, these go red.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session, Worktree};
use wf_tui::input::keymap::Binding;
use wf_tui::model::tree::Tree;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Action, Effect, Key, KeyChord, Keymap, Model, Msg};

const PROJECT: EntityId = EntityId(1);
const WORKTREE: EntityId = EntityId(2);
const SESSION: EntityId = EntityId(3);

fn world() -> Vec<Entity> {
    vec![
        Entity::Project(Project {
            id: PROJECT,
            name: "workflow".into(),
            path: "C:/code/workflow".into(),
        }),
        Entity::Worktree(Worktree {
            id: WORKTREE,
            project: PROJECT,
            name: "feat/x".into(),
            path: "C:/code/workflow-worktrees/feat-x".into(),
            ours: true,
        }),
        Entity::Session(Session {
            id: SESSION,
            parent: WORKTREE,
            name: "fix the tree".into(),
            status: "running".into(),
        }),
    ]
}

fn app() -> App {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 24);
    app.send(Msg::Daemon(Event::Snapshot { entities: world() }));
    app.draw();
    app
}

fn type_in(app: &mut App, text: &str) {
    let keys: Vec<Key> = text.chars().map(Key::Char).collect();
    app.feed(&keys);
}

/// What an overlay says, as one line with the panel's borders and wrapping
/// taken out — a sentence that reads correctly should not have to be asserted
/// in the widths it happened to break at.
fn said(app: &App) -> String {
    app.overlay_lines()
        .join(" ")
        .replace('|', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn requests(app: &App) -> Vec<Request> {
    app.effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send(req) => Some(req.clone()),
            _ => None,
        })
        .collect()
}

/// Open the jump list and choose the first row matching `query`.
fn choose(app: &mut App, query: &str) {
    app.feed(&[Key::Char('/')]);
    type_in(app, query);
    app.feed(&[Key::Enter]);
}

#[test]
fn a_folder_is_typed_in_and_the_daemon_is_asked_to_register_it() {
    let mut app = app();
    app.feed(&[Key::Char('a')]);
    assert!(app.overlay_shows("folder"), "{}", app.dump());

    // Absolute where the test runs: a drive path is relative on Linux, and
    // gets the working directory put in front of it.
    let other = if cfg!(windows) {
        "C:/code/other"
    } else {
        "/code/other"
    };
    type_in(&mut app, other);
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::AddProject { path: other.into() }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_path_pasted_with_quotes_round_it_is_still_that_path() {
    // What copying a folder in Windows Explorer actually gives you.
    let mut app = app();
    app.feed(&[Key::Char('a')]);
    let other = if cfg!(windows) {
        "C:\\code\\other"
    } else {
        "/code/other"
    };
    app.send(Msg::Paste(format!("\"{other}\"")));
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::AddProject { path: other.into() }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn an_empty_folder_asks_for_nothing() {
    let mut app = app();
    app.feed(&[Key::Char('a'), Key::Enter]);
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
}

#[test]
fn the_project_the_daemon_just_made_is_where_the_cursor_goes() {
    let mut app = app();
    let second = EntityId(9);
    let mut world = world();
    world.push(Entity::Project(Project {
        id: second,
        name: "other".into(),
        path: "C:/code/other".into(),
    }));
    app.send(Msg::Daemon(Event::Added { project: second }));
    app.send(Msg::Daemon(Event::Snapshot { entities: world }));
    app.draw();
    assert_eq!(app.selected_label(), "other", "{}", app.dump());
}

#[test]
fn forgetting_a_project_says_that_nothing_on_disk_is_touched() {
    // The sentence that tells this apart from putting a worktree away, which is
    // the row next to it in the same list.
    let mut app = app();
    choose(&mut app, "forget");
    assert!(app.overlay_shows("workflow"), "{}", app.dump());
    let said = said(&app);
    assert!(said.contains("Nothing on disk is touched"), "{said}");

    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget { project: PROJECT }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn forgetting_works_from_any_row_in_the_project() {
    let mut app = app();
    // Down twice: the worktree, then the session inside it.
    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "fix the tree", "{}", app.dump());
    choose(&mut app, "forget");
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget { project: PROJECT }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn saying_no_to_forgetting_asks_for_nothing() {
    let mut app = app();
    choose(&mut app, "forget");
    app.feed(&[Key::Esc]);
    assert!(
        !requests(&app)
            .iter()
            .any(|r| matches!(r, Request::Forget { .. })),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn stopping_everything_is_confirmed_and_then_leaves() {
    let mut app = app();
    choose(&mut app, "stop everything");
    let said = said(&app);
    assert!(said.contains("Every session it holds ends"), "{said}");
    // And it says what closing the window on its own does instead, because that
    // is the thing people expect to be dangerous and is not.
    assert!(said.contains("leaves them running"), "{said}");

    app.feed(&[Key::Char('y')]);
    assert!(
        app.effects.iter().any(|e| matches!(e, Effect::StopDaemon)),
        "{:?}",
        app.effects
    );
}

#[test]
fn neither_of_the_two_that_end_things_is_on_a_key() {
    // Forgetting a project ends every session in it; stopping the daemon ends
    // every session there is. Neither should be one keystroke away, and the
    // place that is true or false is the map, not a list of letters to try.
    let map = Keymap::default();
    assert!(
        map.chords_for(Action::StopDaemon).is_empty(),
        "{:?}",
        map.chords_for(Action::StopDaemon)
    );
    assert!(
        map.chords_for(Action::Forget).is_empty(),
        "{:?}",
        map.chords_for(Action::Forget)
    );
    // And they are still reachable, or the test above would be satisfied by
    // deleting them.
    let mut app = app();
    choose(&mut app, "stop everything");
    assert!(
        app.overlay_shows("Stop the background process"),
        "{}",
        app.dump()
    );
}

#[test]
fn the_help_screen_lists_the_key_that_adds_a_project() {
    let mut app = app();
    app.feed(&[Key::Char('?')]);
    let line = app.overlay_line("add a project");
    assert!(line.contains("a  add a project"), "{line:?}");
}

#[test]
fn rebinding_the_add_key_changes_what_help_says() {
    // The assertion above would pass on any binding at all, because the label
    // it looks for contains an `a` of its own. This is the one that cannot.
    let mut model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    model.keymap = Keymap::from(vec![
        Binding {
            chord: KeyChord::char('w'),
            action: Action::AddProject,
        },
        Binding {
            chord: KeyChord::char('?'),
            action: Action::Help,
        },
    ]);
    let mut app = App::with_model(model, 90, 30);
    app.feed(&[Key::Char('?')]);
    let line = app.overlay_line("add a project");
    assert!(line.contains("w  add a project"), "{line:?}");
    assert!(!line.contains("a  add a project"), "{line:?}");
}
