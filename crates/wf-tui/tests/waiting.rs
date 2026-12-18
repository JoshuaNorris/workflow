//! `w` parks a session as waiting on something outside the app: it gets a
//! circle of its own, and the mark comes off when `w` is pressed again.
//!
//! The daemon's half — holding the mark and dropping it when the session starts
//! working — is tested there; this is what a person sees and presses.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session};
use wf_core::status;
use wf_tui::harness as ids;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

use wf_tui::model::tree::TreeBuilder;

const PROJECT: EntityId = EntityId(1);
const DONE: EntityId = EntityId(2);
const SAVED: EntityId = EntityId(3);

fn row(id: EntityId, name: &str, state: &str, waiting: bool, updated: u64) -> Entity {
    Entity::Session(Session {
        id,
        parent: PROJECT,
        name: name.into(),
        status: state.into(),
        permission_mode: None,
        model: None,
        waiting,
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
            row(DONE, "finished one", status::FINISHED_UNREAD, false, 300),
            row(SAVED, "saved one", status::PAST, false, 200),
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

fn status_of(app: &App, label: &str) -> Option<&'static str> {
    app.model
        .tree
        .rows()
        .iter()
        .find(|r| r.label == label)
        .and_then(|r| r.status)
}

#[test]
fn w_marks_the_selected_session_and_w_again_takes_the_mark_off() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Char('w')]);
    assert_eq!(
        requests(&app),
        [Request::SetWaiting {
            session: DONE,
            on: true
        }]
    );

    // The daemon's answer is the row coming back marked.
    app.send(Msg::Daemon(Event::Upserted(row(
        DONE,
        "finished one",
        status::FINISHED_UNREAD,
        true,
        300,
    ))));
    app.draw();
    assert_eq!(status_of(&app, "finished one"), Some(ids::WAITING));

    app.effects.clear();
    app.feed(&[Key::Char('w')]);
    assert_eq!(
        requests(&app),
        [Request::SetWaiting {
            session: DONE,
            on: false
        }]
    );
}

#[test]
fn a_running_session_keeps_its_own_circle() {
    let mut app = app();
    app.send(Msg::Daemon(Event::Upserted(row(
        DONE,
        "finished one",
        status::RUNNING,
        true,
        300,
    ))));
    app.draw();
    assert_ne!(status_of(&app, "finished one"), Some(ids::WAITING));
}

#[test]
fn a_broken_or_asking_session_marked_after_shows_as_waiting() {
    // Hit a usage limit: the turn failed, or sits at the limit's question, and
    // the person parks it until the limit resets. The mark cannot predate
    // either — the daemon clears it on working and on a new question.
    for state in [status::FAILED, status::NEEDS_FEEDBACK] {
        parked(state);
    }
}

fn parked(state: &'static str) {
    let mut app = app();
    app.send(Msg::Daemon(Event::Upserted(row(
        DONE,
        "finished one",
        state,
        false,
        300,
    ))));
    app.draw();
    assert_ne!(status_of(&app, "finished one"), Some(ids::WAITING));

    app.feed(&[Key::Down, Key::Char('w')]);
    assert_eq!(
        requests(&app),
        [Request::SetWaiting {
            session: DONE,
            on: true
        }]
    );
    app.send(Msg::Daemon(Event::Upserted(row(
        DONE,
        "finished one",
        state,
        true,
        300,
    ))));
    app.draw();
    assert_eq!(status_of(&app, "finished one"), Some(ids::WAITING));
}

#[test]
fn a_project_cannot_be_marked() {
    let mut app = app();
    app.feed(&[Key::Char('w')]);
    let marks: Vec<_> = requests(&app)
        .into_iter()
        .filter(|r| matches!(r, Request::SetWaiting { .. }))
        .collect();
    assert_eq!(marks, [], "{}", app.dump());
}

#[test]
fn a_saved_conversation_can_be_marked_and_shows_it() {
    // What a marked conversation is after the app has been closed and opened
    // again: saved on disk, with the mark kept.
    let mut app = app();
    app.feed(&[Key::Down, Key::Down, Key::Char('w')]);
    let marks: Vec<_> = requests(&app)
        .into_iter()
        .filter(|r| matches!(r, Request::SetWaiting { .. }))
        .collect();
    assert_eq!(
        marks,
        [Request::SetWaiting {
            session: SAVED,
            on: true
        }]
    );

    app.send(Msg::Daemon(Event::Upserted(row(
        SAVED,
        "saved one",
        status::PAST,
        true,
        200,
    ))));
    app.draw();
    assert_eq!(status_of(&app, "saved one"), Some(ids::WAITING));
}

#[test]
fn a_conversation_open_in_another_window_cannot_be_marked() {
    let mut app = app();
    app.send(Msg::Daemon(Event::Upserted(row(
        SAVED,
        "saved one",
        status::ELSEWHERE,
        false,
        200,
    ))));
    app.draw();
    app.feed(&[Key::Down, Key::Down, Key::Char('w')]);
    let marks: Vec<_> = requests(&app)
        .into_iter()
        .filter(|r| matches!(r, Request::SetWaiting { .. }))
        .collect();
    assert_eq!(marks, [], "{}", app.dump());
}
