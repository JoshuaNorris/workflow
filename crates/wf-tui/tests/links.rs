//! One project in several places (M3.27), driven through the app as a person
//! would: a project with a copy here and a copy on a box is one entry, a new
//! task in it asks where to run, and a mark set on it is set on both copies.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session};
use wf_tui::hosts::ids::{tag, tag_event};
use wf_tui::model::tree::TreeBuilder;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

const HOME: &str = "github.com/owner/app";

fn project(id: u64, home: &str) -> Entity {
    Entity::Project(Project {
        id: EntityId(id),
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
        home: home.into(),
    })
}

fn session(id: u64, parent: u64, name: &str) -> Entity {
    Entity::Session(Session {
        id: EntityId(id),
        parent: EntityId(parent),
        name: name.into(),
        status: "running".into(),
        permission_mode: None,
        model: None,
        updated: 0,
        waiting: false,
        muted: false,
    })
}

fn far(e: Entity) -> Entity {
    match tag_event(Event::Upserted(e), 1) {
        Event::Upserted(e) => e,
        _ => unreachable!(),
    }
}

/// The app with `app` here and on the box, a session in each.
fn linked() -> App {
    let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    model.world.set_hosts(&["box".to_string()]);
    let mut app = App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![project(1, HOME), session(2, 1, "near")],
    }));
    app.send(Msg::HostLink(1, LinkEvent::Up));
    app.send(Msg::HostDaemon(
        1,
        Event::Snapshot {
            entities: vec![far(project(1, HOME)), far(session(2, 1, "far"))],
        },
    ));
    app.draw();
    app
}

fn requests(app: &App) -> Vec<Request> {
    app.effects
        .iter()
        .flat_map(|e| match e {
            Effect::Send(req) => vec![req.clone()],
            Effect::SendAll(reqs) => reqs.clone(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn a_linked_project_is_one_entry_and_its_sessions_say_their_machine() {
    let app = linked();
    assert!(app.shows("app +box"), "{}", app.dump());
    assert!(!app.shows("app @box"), "not a second entry: {}", app.dump());
    assert!(
        app.line_containing("> far").contains("far @box"),
        "{}",
        app.dump()
    );
    assert!(
        !app.line_containing("> near").contains("@box"),
        "{}",
        app.dump()
    );
}

#[test]
fn a_new_task_asks_where_to_run_and_starts_on_the_chosen_machine() {
    let mut app = linked();
    // The cursor is on the entry, so nothing points at a machine yet.
    app.feed(&[Key::Char('n')]);
    assert!(app.overlay_shows("where should it run?"), "{}", app.dump());
    assert!(
        app.overlay_shows("here") && app.overlay_shows("box"),
        "{}",
        app.dump()
    );
    app.feed(&[Key::Down, Key::Enter]);
    assert!(app.overlay_shows("what should it do?"), "{}", app.dump());
    app.feed(&"tidy up".chars().map(Key::Char).collect::<Vec<_>>());
    app.feed(&[Key::Enter]);
    assert!(
        requests(&app).contains(&Request::Start {
            parent: tag(EntityId(1), 1),
            branch: None,
            prompt: "tidy up".into(),
        }),
        "{:?}",
        requests(&app)
    );

    // Next time the box is offered first.
    app.feed(&[Key::Char('n')]);
    assert!(app.overlay_line("box").contains("> box"), "{}", app.dump());
}

#[test]
fn a_machine_that_is_down_is_shown_but_cannot_be_chosen() {
    let mut app = linked();
    app.send(Msg::HostLink(
        1,
        LinkEvent::Down("Connection timed out".into()),
    ));
    app.draw();
    app.feed(&[Key::Char('n')]);
    assert!(
        app.overlay_line("box").contains("reconnecting"),
        "{}",
        app.dump()
    );
    // Down from "here" goes nowhere: the box cannot be chosen.
    app.feed(&[Key::Down, Key::Enter]);
    app.feed(&"x".chars().map(Key::Char).collect::<Vec<_>>());
    app.feed(&[Key::Enter]);
    assert!(
        requests(&app).contains(&Request::Start {
            parent: EntityId(1),
            branch: None,
            prompt: "x".into(),
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_mark_on_a_linked_project_is_set_on_every_copy() {
    let mut app = linked();
    app.feed(&[Key::Char('t')]);
    let sent = requests(&app);
    for project in [EntityId(1), tag(EntityId(1), 1)] {
        assert!(
            sent.contains(&Request::SetLater { project, on: true }),
            "{sent:?}"
        );
    }
}

#[test]
fn same_project_on_a_linked_entry_asks_before_telling_copies_apart() {
    let mut app = linked();
    app.feed(&[Key::Char('/')]);
    app.feed(&"same project".chars().map(Key::Char).collect::<Vec<_>>());
    app.feed(&[Key::Enter]);
    app.draw();
    assert!(app.overlay_shows("tell its copies apart"), "{}", app.dump());
    assert!(app.shows("app +box"), "nothing split yet: {}", app.dump());

    // Changing your mind leaves it linked.
    app.feed(&[Key::Esc]);
    app.draw();
    assert!(app.shows("app +box"), "{}", app.dump());

    app.feed(&[Key::Char('/')]);
    app.feed(&"same project".chars().map(Key::Char).collect::<Vec<_>>());
    app.feed(&[Key::Enter, Key::Enter]);
    app.draw();
    assert!(app.shows("app @box"), "split on purpose: {}", app.dump());
}

#[test]
fn a_project_with_no_home_is_linked_by_hand_from_the_jump_list() {
    let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    model.world.set_hosts(&["box".to_string()]);
    let mut app = App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![project(1, "")],
    }));
    app.send(Msg::HostLink(1, LinkEvent::Up));
    app.send(Msg::HostDaemon(
        1,
        Event::Snapshot {
            entities: vec![far(project(1, ""))],
        },
    ));
    app.draw();
    assert!(app.shows("app @box"), "two entries first: {}", app.dump());

    app.feed(&[Key::Char('/')]);
    app.feed(&"same project".chars().map(Key::Char).collect::<Vec<_>>());
    app.feed(&[Key::Enter]);
    assert!(app.overlay_shows("same project as"), "{}", app.dump());
    app.feed(&[Key::Enter]);
    app.draw();
    assert!(app.shows("app +box"), "{}", app.dump());
    assert!(!app.shows("app @box"), "{}", app.dump());
}

/// The app with an archived `app` here and a copy on the box that is not,
/// with the box asleep or awake.
fn archived_here(box_answers: bool, box_has: Vec<Entity>) -> App {
    let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    model.world.set_hosts(&["box".to_string()]);
    let mut app = App::with_model(model, 110, 24);
    let mut here = project(1, HOME);
    if let Entity::Project(p) = &mut here {
        p.archived = true;
    }
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![here],
    }));
    app.send(Msg::HostLink(1, LinkEvent::Up));
    let mut there = vec![far(project(1, HOME))];
    there.extend(box_has.into_iter().map(far));
    app.send(Msg::HostDaemon(1, Event::Snapshot { entities: there }));
    if !box_answers {
        app.send(Msg::HostLink(1, LinkEvent::Down("timed out".into())));
    }
    app.draw();
    app.effects.clear();
    app
}

fn first_row(app: &App) -> String {
    app.model.tree.rows()[0].label.clone()
}

#[test]
fn a_sleeping_machines_empty_copy_does_not_keep_a_project_out_of_the_archive() {
    let mut app = archived_here(false, vec![]);
    assert_eq!(first_row(&app), "archive", "{}", app.dump());
    // And from in there, Backspace is still the way back out.
    app.feed(&[Key::Right, Key::Right, Key::Backspace]);
    assert!(
        requests(&app).contains(&Request::SetArchived {
            project: EntityId(1),
            on: false
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_sleeping_machines_copy_with_something_in_it_still_lists_the_project() {
    let app = archived_here(false, vec![session(2, 1, "far")]);
    assert!(first_row(&app).starts_with("app"), "{}", app.dump());
}

#[test]
fn backspace_archives_a_listed_project_whose_copy_here_already_is() {
    let mut app = archived_here(true, vec![]);
    assert!(first_row(&app).starts_with("app"), "{}", app.dump());
    app.feed(&[Key::Backspace]);
    assert!(app.overlay_shows("Archive app?"), "{}", app.dump());
    app.feed(&[Key::Char('y')]);
    for project in [EntityId(1), tag(EntityId(1), 1)] {
        assert!(
            requests(&app).contains(&Request::SetArchived { project, on: true }),
            "{:?}",
            requests(&app)
        );
    }
}
