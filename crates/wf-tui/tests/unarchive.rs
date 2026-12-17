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

// One project on this machine and a box (M3.27): the list is every copy's.

mod linked {
    use super::harness::App;
    use super::{put_away, requests};

    use wf_core::proto::{Archived, Entity, EntityId, Event, Project, Request};
    use wf_tui::hosts::ids::{tag, tag_event};
    use wf_tui::model::tree::TreeBuilder;
    use wf_tui::msg::LinkEvent;
    use wf_tui::theme::{Caps, Theme};
    use wf_tui::{Key, Model, Msg};

    const HERE: EntityId = EntityId(1);

    fn far() -> EntityId {
        tag(EntityId(1), 1)
    }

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

    fn app() -> App {
        let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
        model.world.set_hosts(&["box".to_string()]);
        let mut app = App::with_model(model, 110, 24);
        app.send(Msg::Link(LinkEvent::Up));
        app.send(Msg::Daemon(Event::Snapshot {
            entities: vec![project()],
        }));
        app.send(Msg::HostLink(1, LinkEvent::Up));
        app.send(Msg::HostDaemon(
            1,
            tag_event(
                Event::Snapshot {
                    entities: vec![project()],
                },
                1,
            ),
        ));
        app.draw();
        app
    }

    fn answer(app: &mut App, copy: EntityId, conversations: Vec<Archived>) {
        let host = if copy == HERE { None } else { Some(1) };
        let event = Event::Archived {
            project: copy,
            conversations,
        };
        match host {
            None => app.send(Msg::Daemon(event)),
            Some(h) => app.send(Msg::HostDaemon(h, event)),
        };
        app.draw();
    }

    fn at(id: &str, title: &str, updated: u64) -> Archived {
        Archived {
            updated,
            ..put_away(id, title)
        }
    }

    #[test]
    fn u_asks_every_copy() {
        let mut app = app();
        app.feed(&[Key::Char('u')]);
        let asked = requests(&app);
        assert!(
            asked.contains(&Request::ListArchived { project: HERE }),
            "{asked:?}"
        );
        assert!(
            asked.contains(&Request::ListArchived { project: far() }),
            "{asked:?}"
        );
    }

    #[test]
    fn the_list_waits_for_every_copy_then_shows_them_together_newest_first() {
        let mut app = app();
        app.feed(&[Key::Char('u')]);
        answer(&mut app, HERE, vec![at("aaa", "laptop work", 100)]);
        assert!(
            !app.shows("laptop work"),
            "not until the box has answered: {}",
            app.dump()
        );

        answer(&mut app, far(), vec![at("bbb", "box work", 200)]);
        assert!(app.overlay_shows("laptop work"), "{}", app.dump());
        assert!(app.overlay_shows("box work"), "{}", app.dump());
        assert!(
            app.line_containing("box work").contains("@box"),
            "{}",
            app.dump()
        );
        assert!(
            !app.line_containing("laptop work").contains("@box"),
            "{}",
            app.dump()
        );
        let lines = app.overlay_lines();
        let pos = |t: &str| lines.iter().position(|l| l.contains(t)).unwrap();
        assert!(
            pos("box work") < pos("laptop work"),
            "newest first: {}",
            app.dump()
        );

        // The box's comes back on the box.
        app.effects.clear();
        app.feed(&[Key::Enter]);
        assert_eq!(
            requests(&app),
            vec![Request::Unarchive {
                project: far(),
                id: "bbb".into()
            }]
        );
    }

    #[test]
    fn a_box_that_is_down_is_named_rather_than_left_out() {
        let mut app = app();
        app.send(Msg::HostLink(
            1,
            LinkEvent::Down("Connection timed out".into()),
        ));
        app.feed(&[Key::Char('u')]);
        let asked = requests(&app);
        assert!(
            !asked.contains(&Request::ListArchived { project: far() }),
            "{asked:?}"
        );
        answer(&mut app, HERE, vec![at("aaa", "laptop work", 100)]);
        assert!(app.overlay_shows("laptop work"), "{}", app.dump());
        assert!(app.overlay_shows("Could not reach box"), "{}", app.dump());
    }

    #[test]
    fn a_box_that_drops_before_answering_does_not_hold_the_list_up() {
        let mut app = app();
        app.feed(&[Key::Char('u')]);
        answer(&mut app, HERE, Vec::new());
        app.send(Msg::HostLink(1, LinkEvent::Down("Connection reset".into())));
        app.draw();
        assert!(
            app.overlay_shows("Nothing has been put away for app"),
            "{}",
            app.dump()
        );
        assert!(app.overlay_shows("Could not reach box"), "{}", app.dump());
    }
}
