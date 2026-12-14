//! `s` mutes the session under the cursor, or on a project row the project, so
//! it makes no sound; `s` again unmutes it. The row says "muted" and nothing
//! else about it changes.
//!
//! The daemon's half — keeping the mark and writing it down where the sound
//! hook looks — is tested there; this is what a person sees and presses.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session};
use wf_core::status;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

use wf_tui::model::tree::TreeBuilder;

const PROJECT: EntityId = EntityId(1);
const DONE: EntityId = EntityId(2);

fn project(muted: bool) -> Entity {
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
        muted,
        elsewhere: 0,
        agent: String::new(),
        home: String::new(),
    })
}

fn session(muted: bool) -> Entity {
    Entity::Session(Session {
        id: DONE,
        parent: PROJECT,
        name: "finished one".into(),
        status: status::FINISHED_UNREAD.into(),
        permission_mode: None,
        model: None,
        waiting: false,
        muted,
        updated: 300,
    })
}

fn app() -> App {
    let model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![project(false), session(false)],
    }));
    app.draw();
    app.effects.clear();
    app
}

fn mutes(app: &App) -> Vec<Request> {
    app.effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send(req @ Request::SetMuted { .. }) => Some(req.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn s_mutes_the_selected_session_and_s_again_unmutes_it() {
    let mut app = app();
    app.feed(&[Key::Down, Key::Char('s')]);
    assert_eq!(
        mutes(&app),
        [Request::SetMuted {
            target: DONE,
            on: true
        }]
    );

    let before = app.dump();
    assert!(!before.contains("muted"), "{before}");
    app.send(Msg::Daemon(Event::Upserted(session(true))));
    app.draw();
    let after = app.dump();
    assert!(after.contains("finished one muted"), "{after}");

    app.effects.clear();
    app.feed(&[Key::Char('s')]);
    assert_eq!(
        mutes(&app),
        [Request::SetMuted {
            target: DONE,
            on: false
        }]
    );
}

#[test]
fn on_a_project_row_s_mutes_the_project() {
    let mut app = app();
    app.feed(&[Key::Char('s')]);
    assert_eq!(
        mutes(&app),
        [Request::SetMuted {
            target: PROJECT,
            on: true
        }]
    );

    app.send(Msg::Daemon(Event::Upserted(project(true))));
    app.draw();
    assert!(app.dump().contains("workflow muted"), "{}", app.dump());

    app.effects.clear();
    app.feed(&[Key::Char('s')]);
    assert_eq!(
        mutes(&app),
        [Request::SetMuted {
            target: PROJECT,
            on: false
        }]
    );
}

#[test]
fn a_muted_session_keeps_its_own_status() {
    let mut app = app();
    let unmuted = app
        .model
        .tree
        .rows()
        .iter()
        .find(|r| r.label == "finished one")
        .and_then(|r| r.status);
    app.send(Msg::Daemon(Event::Upserted(session(true))));
    app.draw();
    let muted = app
        .model
        .tree
        .rows()
        .iter()
        .find(|r| r.label == "finished one")
        .and_then(|r| r.status);
    assert_eq!(unmuted, muted);
}
