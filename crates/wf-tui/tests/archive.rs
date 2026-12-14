//! Archived projects: a folder at the bottom of the list, opened like a
//! project, and Backspace on a project to put it in or take it back out.
//!
//! Driven through the app, as a person would. What the daemon does with a
//! `SetArchived` — putting the project's conversations away — is tested on its
//! side.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session};
use wf_core::status;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

use wf_tui::model::tree::{NodeKind, TreeBuilder};

const CURRENT: EntityId = EntityId(1);
const OLD: EntityId = EntityId(2);
const LEFT_OVER: EntityId = EntityId(3);

fn project(id: EntityId, name: &str, archived: bool) -> Entity {
    Entity::Project(Project {
        id,
        name: name.into(),
        path: format!("C:/code/{name}"),
        isolated: false,
        account: String::new(),
        pinned: false,
        later: false,
        archived,
        priority: false,
        muted: false,
        elsewhere: 0,
        agent: String::new(),
        home: String::new(),
    })
}

fn app(old_archived: bool) -> App {
    let model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![
            project(OLD, "old", old_archived),
            project(CURRENT, "current", false),
            // Open in another window, so archiving left it where it was.
            Entity::Session(Session {
                id: LEFT_OVER,
                parent: OLD,
                name: "still open".into(),
                status: status::ELSEWHERE.into(),
                permission_mode: None,
                model: None,
                waiting: false,
                muted: false,
                updated: 100,
            }),
        ],
    }));
    app.draw();
    app.effects.clear();
    app
}

fn labels(app: &App) -> Vec<&str> {
    app.model
        .tree
        .rows()
        .iter()
        .map(|r| r.label.as_str())
        .collect()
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

#[test]
fn an_archived_project_is_in_a_folded_folder_at_the_very_bottom() {
    let app = app(true);
    assert_eq!(
        labels(&app),
        ["current", "archive"],
        "the folder starts folded, below everything, even though the project \
         in it has a conversation open elsewhere"
    );
    let last = app.model.tree.rows().last().expect("rows");
    assert_eq!(last.kind, NodeKind::Folder);
    assert!(last.collapsed);
}

#[test]
fn there_is_no_folder_while_nothing_is_archived() {
    let app = app(false);
    assert!(!labels(&app).contains(&"archive"), "{:?}", labels(&app));
}

#[test]
fn the_folder_opens_like_a_project_to_show_its_projects_and_their_sessions() {
    let mut app = app(true);
    app.feed(&[Key::Down, Key::Right]);
    assert_eq!(labels(&app), ["current", "archive", "old", "still open"]);
    app.feed(&[Key::Right]);
    assert_eq!(app.selected_label(), "old");
}

#[test]
fn backspace_on_a_project_asks_before_archiving_it() {
    let mut app = app(false);
    // At the top: its conversation open elsewhere counts as something going.
    assert_eq!(app.selected_label(), "old");
    app.feed(&[Key::Backspace]);
    assert!(app.overlay_shows("Archive old?"), "{}", app.dump());
    assert!(
        requests(&app).is_empty(),
        "nothing is sent until they say yes: {:?}",
        requests(&app)
    );
    app.feed(&[Key::Char('y')]);
    assert_eq!(
        requests(&app),
        [Request::SetArchived {
            project: OLD,
            on: true
        }]
    );
}

#[test]
fn backspace_on_an_archived_project_brings_it_back_without_asking() {
    let mut app = app(true);
    app.feed(&[Key::Down, Key::Right, Key::Right, Key::Backspace]);
    assert_eq!(
        requests(&app),
        [Request::SetArchived {
            project: OLD,
            on: false
        }]
    );
    assert!(!app.shows("Archive old?"), "{}", app.dump());
}

#[test]
fn backspace_on_the_folder_does_nothing() {
    let mut app = app(true);
    app.feed(&[Key::Down, Key::Backspace]);
    assert_eq!(app.selected_label(), "archive");
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
}

#[test]
fn a_project_archived_while_the_app_is_open_arrives_in_a_folded_folder() {
    let mut app = app(false);
    app.send(Msg::Daemon(Event::Upserted(project(OLD, "old", true))));
    app.draw();
    assert_eq!(labels(&app), ["current", "archive"]);

    // Opened, it stays open through the next change.
    app.feed(&[Key::Down, Key::Right]);
    app.send(Msg::Daemon(Event::Upserted(project(
        CURRENT, "current", false,
    ))));
    app.draw();
    assert_eq!(labels(&app), ["current", "archive", "old", "still open"]);
}

#[test]
fn the_archive_is_always_in_alphabetical_order() {
    let mut app = app(true);
    // Put in out of order, and in mixed case: the list's own order and the
    // case of the first letter both lose to the name.
    for (id, name) in [(10, "zebra"), (11, "Apple"), (12, "mango"), (13, "banana")] {
        app.send(Msg::Daemon(Event::Upserted(project(
            EntityId(id),
            name,
            true,
        ))));
    }
    app.draw();
    app.feed(&[Key::Down, Key::Right]);
    assert_eq!(
        labels(&app),
        [
            "current",
            "archive",
            "Apple",
            "banana",
            "mango",
            "old",
            "still open",
            "zebra"
        ]
    );
}

#[test]
fn coming_out_of_the_archive_puts_the_project_back_with_the_others() {
    let mut app = app(true);
    app.send(Msg::Daemon(Event::Upserted(project(OLD, "old", false))));
    app.draw();
    assert!(!labels(&app).contains(&"archive"), "{:?}", labels(&app));
    assert!(labels(&app).contains(&"old"), "{:?}", labels(&app));
}
