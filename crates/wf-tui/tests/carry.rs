//! Moving a session to another machine (M3.29), driven as a person would.

mod harness;

use harness::App;

use wf_core::links::Place;
use wf_core::proto::{Carried, Carry, Entity, EntityId, Event, Project, Request, Session};
use wf_tui::hosts::ids::tag_event;
use wf_tui::model::tree::TreeBuilder;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

fn project() -> Entity {
    Entity::Project(Project {
        id: EntityId(1),
        name: "app".into(),
        path: "C:/app".into(),
        isolated: false,
        account: String::new(),
        pinned: false,
        later: false,
        archived: false,
        priority: false,
        muted: false,
        elsewhere: 0,
        agent: String::new(),
        home: "github.com/owner/app".into(),
    })
}

fn session(name: &str, status: &str) -> Entity {
    Entity::Session(Session {
        id: EntityId(2),
        parent: EntityId(1),
        name: name.into(),
        status: status.into(),
        permission_mode: None,
        model: None,
        updated: 0,
        waiting: false,
        muted: false,
    })
}

fn snapshot(entities: Vec<Entity>) -> Event {
    Event::Snapshot { entities }
}

/// One project on the box with a session in it, and a copy here or not.
fn app(status: &str, copy_here: bool) -> App {
    let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    model.world.set_hosts(&["box".to_string()]);
    let mut app = App::with_model(model, 110, 30);
    app.send(Msg::Link(LinkEvent::Up));
    let here = if copy_here { vec![project()] } else { vec![] };
    app.send(Msg::Daemon(snapshot(here)));
    app.send(Msg::HostLink(1, LinkEvent::Up));
    let there = snapshot(vec![project(), session("far", status)]);
    app.send(Msg::HostDaemon(1, tag_event(there, 1)));
    app.draw();
    // Onto the session.
    app.feed(&[Key::Down]);
    app.feed(&[Key::Char('/')]);
    app.feed(
        &"move this session"
            .chars()
            .map(Key::Char)
            .collect::<Vec<_>>(),
    );
    app.feed(&[Key::Enter]);
    app.draw();
    app
}

fn carries(app: &App) -> Vec<Carry> {
    let sent = app.effects.iter().filter_map(|e| match e {
        Effect::Send(Request::Carry(carry)) => Some(carry.clone()),
        _ => None,
    });
    sent.collect()
}

#[test]
fn a_session_is_moved_to_the_machine_chosen_and_what_stayed_is_said() {
    let mut app = app("finished", true);
    assert!(
        app.overlay_shows("move it to which machine?"),
        "{}",
        app.dump()
    );
    assert!(
        app.overlay_shows("here") && !app.overlay_shows("box"),
        "{}",
        app.dump()
    );
    app.feed(&[Key::Enter]);
    app.draw();
    let place = |machine: &str| Place {
        machine: machine.into(),
        path: "C:/app".into(),
        agent: String::new(),
    };
    let want = Carry {
        from: place("box"),
        // As the box knows it.
        session: EntityId(2),
        to: place(""),
    };
    assert_eq!(carries(&app), [want]);
    assert!(
        app.overlay_shows("Moving it to this machine"),
        "{}",
        app.dump()
    );

    app.send(Msg::Daemon(Event::Carried(Carried {
        machine: String::new(),
        left: vec!["C:/app/.env - a private file".into()],
    })));
    app.draw();
    assert!(
        app.overlay_shows("is on this machine now"),
        "{}",
        app.dump()
    );
    assert!(
        app.overlay_shows("- C:/app/.env - a private file"),
        "{}",
        app.dump()
    );
    app.feed(&[Key::Esc]);
    app.draw();
    assert!(
        !app.shows("Moving it"),
        "one panel, not two: {}",
        app.dump()
    );
}

#[test]
fn one_still_working_or_with_nowhere_to_go_is_explained() {
    let busy = app("running", true);
    assert!(busy.overlay_shows("still working"), "{}", busy.dump());
    let alone = app("finished", false);
    assert!(
        alone.overlay_shows("No other machine has a copy"),
        "{}",
        alone.dump()
    );
}
