//! Bringing a put-away conversation back: `u` on a project asks the daemon what
//! is there, the answer is a list to choose from, and Enter asks for the one
//! under the cursor. Driven through the app, as a person would.

mod harness;

use harness::App;

use wf_core::proto::{Archived, Entity, EntityId, Event, Project, Request, Session};
use wf_tui::model::tree::Tree;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

const PROJECT: EntityId = EntityId(1);
const SESSION: EntityId = EntityId(2);

fn app() -> App {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 24);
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
            Entity::Session(Session {
                id: SESSION,
                parent: PROJECT,
                name: "still here".into(),
                status: "saved".into(),
                permission_mode: None,
                model: None,
                waiting: false,
                muted: false,
                updated: 0,
            }),
        ],
    }));
    app.draw();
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

fn put_away(id: &str, title: &str) -> Archived {
    Archived {
        id: id.into(),
        title: title.into(),
        updated: 0,
    }
}

#[test]
fn u_asks_the_daemon_what_the_projects_has_put_away() {
    let mut app = app();
    app.feed(&[Key::Char('u')]);
    assert!(requests(&app).contains(&Request::ListArchived { project: PROJECT }));
}

#[test]
fn the_answer_is_a_list_and_enter_brings_back_the_one_under_the_cursor() {
    let mut app = app();
    app.feed(&[Key::Char('u')]);
    app.send(Msg::Daemon(Event::Archived {
        project: PROJECT,
        conversations: vec![
            put_away("aaa", "fix the build"),
            put_away("bbb", "old idea"),
        ],
    }));
    app.draw();
    assert!(app.overlay_shows("fix the build"), "{}", app.dump());
    assert!(app.overlay_shows("old idea"), "{}", app.dump());

    app.effects.clear();
    app.feed(&[Key::Down, Key::Enter]);
    assert_eq!(
        requests(&app),
        vec![Request::Unarchive {
            project: PROJECT,
            id: "bbb".into()
        }]
    );
    app.draw();
    assert!(!app.shows("old idea"), "it closes: {}", app.dump());
}

#[test]
fn esc_leaves_the_list_and_asks_for_nothing() {
    let mut app = app();
    app.feed(&[Key::Char('u')]);
    app.send(Msg::Daemon(Event::Archived {
        project: PROJECT,
        conversations: vec![put_away("aaa", "fix the build")],
    }));
    app.effects.clear();
    app.feed(&[Key::Esc]);
    assert!(requests(&app).is_empty());
    app.draw();
    assert!(!app.shows("fix the build"), "{}", app.dump());
}

#[test]
fn nothing_put_away_is_said_rather_than_an_empty_list() {
    let mut app = app();
    app.feed(&[Key::Char('u')]);
    app.send(Msg::Daemon(Event::Archived {
        project: PROJECT,
        conversations: Vec::new(),
    }));
    app.draw();
    assert!(
        app.overlay_shows("Nothing has been put away for workflow"),
        "{}",
        app.dump()
    );
}

#[test]
fn an_answer_nobody_here_asked_for_opens_nothing() {
    let mut app = app();
    app.send(Msg::Daemon(Event::Archived {
        project: PROJECT,
        conversations: vec![put_away("aaa", "fix the build")],
    }));
    app.draw();
    assert!(!app.shows("fix the build"), "{}", app.dump());
}
