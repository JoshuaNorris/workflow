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
        waiting,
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
fn a_session_that_needs_you_or_is_broken_keeps_its_own_circle() {
    for state in [status::NEEDS_FEEDBACK, status::FAILED, status::RUNNING] {
        let mut app = app();
        app.send(Msg::Daemon(Event::Upserted(row(
            DONE,
            "finished one",
            state,
            true,
            300,
        ))));
        app.draw();
        assert_ne!(
            status_of(&app, "finished one"),
            Some(ids::WAITING),
            "{state}"
        );
    }
}

#[test]
fn only_a_live_conversation_can_be_marked() {
    let mut app = app();
    // On the project, then on a conversation that is only saved on disk.
    app.feed(&[Key::Char('w')]);
    app.feed(&[Key::Down, Key::Down, Key::Char('w')]);
    let marks: Vec<_> = requests(&app)
        .into_iter()
        .filter(|r| matches!(r, Request::SetWaiting { .. }))
        .collect();
    assert_eq!(marks, [], "{}", app.dump());
}
