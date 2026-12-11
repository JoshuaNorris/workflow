//! A project's list is its conversations: the ones running, the ones saved on
//! disk, and the ones open in another window — one level, newest first — and
//! Enter on a saved one picks it up.
//!
//! Driven through the app, as a person would. What the daemon does with a
//! `StartAgain` for one of these rows is tested on its side.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session};
use wf_core::status;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

use wf_tui::model::tree::TreeBuilder;

const PROJECT: EntityId = EntityId(1);
const RUNNING: EntityId = EntityId(2);
const SAVED: EntityId = EntityId(3);
const ELSEWHERE: EntityId = EntityId(4);

fn row(id: EntityId, name: &str, state: &str, updated: u64) -> Entity {
    Entity::Session(Session {
        id,
        parent: PROJECT,
        name: name.into(),
        status: state.into(),
        permission_mode: None,
        model: None,
        waiting: false,
        muted: false,
        updated,
    })
}

fn app() -> App {
    let model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![
            Entity::Project(Project {
                id: PROJECT,
                name: "workflow".into(),
                path: "C:/code/workflow".into(),
                isolated: false,
                account: String::new(),
                pinned: false,
                later: false,
                archived: false,
                priority: false,
                muted: false,
                elsewhere: 0,
                agent: String::new(),
                home: String::new(),
            }),
            // Dated so the list reads: running, saved, elsewhere.
            row(RUNNING, "the live one", status::RUNNING, 300),
            row(SAVED, "last week's work", status::PAST, 200),
            row(ELSEWHERE, "in a terminal", status::ELSEWHERE, 100),
        ],
    }));
    app.draw();
    app.effects.clear();
    app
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

fn attached(app: &App) -> Option<EntityId> {
    app.model.pane.as_ref().map(|p| p.session)
}

#[test]
fn a_project_lists_its_conversations_newest_first() {
    let app = app();
    // Read off the tree, not the screen: the pane's border carries a name too.
    let labels: Vec<&str> = app
        .model
        .tree
        .rows()
        .iter()
        .map(|r| r.label.as_str())
        .collect();
    assert_eq!(
        labels,
        [
            "workflow",
            "the live one",
            "last week's work",
            "in a terminal"
        ]
    );
}

#[test]
fn a_project_says_which_account_it_runs_as() {
    let model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![Entity::Project(Project {
            id: PROJECT,
            name: "merger-app".into(),
            path: "C:/code/merger-app".into(),
            isolated: false,
            account: "merger".into(),
            pinned: false,
            later: false,
            archived: false,
            priority: false,
            muted: false,
            elsewhere: 0,
            agent: String::new(),
            home: String::new(),
        })],
    }));
    app.draw();
    assert!(app.shows("merger-app (merger)"), "{}", app.dump());
}

#[test]
fn the_account_is_chosen_from_the_jump_list_and_blank_gives_it_back_to_the_file() {
    let mut app = app();
    app.feed(&[Key::Char('/')]);
    for c in "choose this project".chars() {
        app.feed(&[Key::Char(c)]);
    }
    app.feed(&[Key::Enter]);
    for c in "titan".chars() {
        app.feed(&[Key::Char(c)]);
    }
    app.feed(&[Key::Enter]);
    assert!(
        requests(&app).contains(&Request::SetAccount {
            project: PROJECT,
            account: Some("titan".into()),
        }),
        "{:?}",
        requests(&app)
    );

    app.effects.clear();
    app.feed(&[Key::Char('/')]);
    for c in "choose this project".chars() {
        app.feed(&[Key::Char(c)]);
    }
    app.feed(&[Key::Enter, Key::Enter]);
    assert!(
        requests(&app).contains(&Request::SetAccount {
            project: PROJECT,
            account: None,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn only_a_running_conversation_gets_a_pane() {
    let mut app = app();
    assert_eq!(
        attached(&app),
        Some(RUNNING),
        "the project shows its live one"
    );

    // Onto the saved one: the live one's screen must not stay up beside a
    // different name — Enter would type into it.
    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "last week's work");
    assert_eq!(attached(&app), None, "{}", app.dump());
    assert!(
        requests(&app)
            .iter()
            .all(|r| !matches!(r, Request::Attach { session, .. } if *session == SAVED)),
        "and nothing asked the daemon for a screen it does not have: {:?}",
        requests(&app)
    );
    assert!(app.shows("right picks it up"), "{}", app.dump());

    // And back: switching is just moving.
    app.feed(&[Key::Up]);
    assert_eq!(attached(&app), Some(RUNNING));
}

/// Marked as waiting, a saved conversation is drawn as waiting — and is still
/// saved. Reading the drawn status asked the daemon for its screen, which came
/// back "no session N" after five seconds of looking.
#[test]
fn a_saved_one_marked_waiting_is_still_not_attached_to() {
    let model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    let Entity::Session(mut marked) = row(SAVED, "last week's work", status::PAST, 200) else {
        unreachable!()
    };
    marked.waiting = true;
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![
            Entity::Project(Project {
                id: PROJECT,
                name: "workflow".into(),
                path: "C:/code/workflow".into(),
                isolated: false,
                account: String::new(),
                pinned: false,
                later: false,
                archived: false,
                priority: false,
                muted: false,
                elsewhere: 0,
                agent: String::new(),
                home: String::new(),
            }),
            Entity::Session(marked),
        ],
    }));
    app.draw();
    app.feed(&[Key::Down]);
    assert_eq!(app.selected_label(), "last week's work");
    assert_eq!(attached(&app), None, "{}", app.dump());
    assert!(
        requests(&app)
            .iter()
            .all(|r| !matches!(r, Request::Attach { .. })),
        "{:?}",
        requests(&app)
    );
    assert!(app.shows("right picks it up"), "{}", app.dump());

    app.feed(&[Key::Right]);
    assert!(
        requests(&app).contains(&Request::StartAgain { session: SAVED }),
        "and it is picked up like any saved one: {:?}",
        requests(&app)
    );
}

#[test]
fn right_on_a_saved_one_picks_it_up_without_asking() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Down, Key::Right]);
    assert!(
        requests(&app).contains(&Request::StartAgain { session: SAVED }),
        "{:?}",
        requests(&app)
    );
    assert!(!app.model.pane_locked, "nothing to type into yet");
}

#[test]
fn right_on_one_open_elsewhere_explains_instead_of_starting_a_second_copy() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Down, Key::Down, Key::Right]);
    assert_eq!(app.selected_label(), "in a terminal");
    assert!(app.overlay_shows("another window"), "{}", app.dump());
    assert!(
        requests(&app)
            .iter()
            .all(|r| !matches!(r, Request::StartAgain { .. })),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn right_on_a_running_one_takes_the_pane() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Right]);
    assert_eq!(app.selected_label(), "the live one");
    assert!(app.model.pane_locked);
}

#[test]
fn the_row_picked_up_follows_it_in() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Down, Key::Right]);
    // What the daemon does: the new row arrives, the saved one goes, and the
    // client that asked is told which is its own.
    app.send(Msg::Daemon(Event::Upserted(row(
        EntityId(9),
        "last week's work",
        status::FRESH,
        400,
    ))));
    app.send(Msg::Daemon(Event::Removed(SAVED)));
    app.send(Msg::Daemon(Event::Started {
        session: EntityId(9),
    }));
    app.draw();
    assert_eq!(app.selected_label(), "last week's work");
    assert_eq!(attached(&app), Some(EntityId(9)), "{}", app.dump());
}

#[test]
fn backspace_on_a_conversation_archives_it_without_asking() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Down, Key::Backspace]);
    assert_eq!(app.selected_label(), "last week's work");
    assert!(
        requests(&app).contains(&Request::Archive { session: SAVED }),
        "{:?}",
        requests(&app)
    );
    assert!(
        app.model.overlays.is_empty(),
        "no question first: {}",
        app.dump()
    );

    // A running one is archived the same way; the daemon ends it first.
    let mut app = self::app();
    app.feed(&[Key::Down, Key::Backspace]);
    assert!(
        requests(&app).contains(&Request::Archive { session: RUNNING }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn backspace_on_one_open_elsewhere_asks_and_on_a_project_archives_no_conversation() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Down, Key::Down, Key::Backspace]);
    assert_eq!(app.selected_label(), "in a terminal");
    assert!(app.overlay_shows("looks open in another"), "{}", app.dump());
    assert!(
        requests(&app)
            .iter()
            .all(|r| !matches!(r, Request::Archive { .. } | Request::ArchiveAnyway { .. })),
        "nothing is sent until they say yes: {:?}",
        requests(&app)
    );
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::ArchiveAnyway { session: ELSEWHERE }),
        "{:?}",
        requests(&app)
    );

    let mut app = self::app();
    app.feed(&[Key::Backspace]);
    assert!(
        requests(&app)
            .iter()
            .all(|r| !matches!(r, Request::Archive { .. })),
        "a project is not a conversation: {:?}",
        requests(&app)
    );
    assert!(
        app.overlay_shows("Archive workflow?"),
        "it asks about archiving the project instead: {}",
        app.dump()
    );
}
