//! The app on the daemon's word: the tree from its snapshot and changes, the
//! pane following the selection to a session, and a lost daemon shown as lost
//! rather than as a frozen screen.
//!
//! The first half feeds `update` the events a daemon would send. The second
//! starts a real daemon on a test instance and drives the real app at it,
//! through the real link task, end to end.

mod harness;

use std::sync::Arc;
use std::time::Duration;

use ratatui::backend::TestBackend;
use ratatui::Terminal;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{timeout, Instant};

use harness::App;
use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session};
use wf_core::screen::Grid;
use wf_core::transport;
use wf_tui::model::tree::TreeBuilder;
use wf_tui::model::Link;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{link, Effect, Key, Model, Msg};

const PROJECT: EntityId = EntityId(1);
const FIRST: EntityId = EntityId(2);
const SECOND: EntityId = EntityId(3);

fn project() -> Entity {
    Entity::Project(Project {
        id: PROJECT,
        name: "workflow".into(),
        path: String::new(),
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
    })
}

fn session(id: EntityId, name: &str, status: &str) -> Entity {
    Entity::Session(Session {
        id,
        parent: PROJECT,
        name: name.into(),
        status: status.into(),
        permission_mode: None,
        model: None,
        waiting: false,
        muted: false,
        // The list is newest first, so the earlier row is dated later: these
        // tests read "first" and "second" top to bottom.
        updated: 100 - id.0,
    })
}

fn world() -> Vec<Entity> {
    vec![
        project(),
        session(FIRST, "first", "fresh"),
        session(SECOND, "second", "running"),
    ]
}

/// The app as `main` starts it: an empty tree, waiting on the daemon.
fn waiting() -> App {
    let model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    App::with_model(model, 110, 24)
}

/// Connected, with `world()` delivered, and the effects so far cleared.
fn connected() -> App {
    let mut app = waiting();
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot { entities: world() }));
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

fn frame_saying(session: EntityId, text: &str) -> Msg {
    let mut grid = Grid::blank(20, 2);
    for (i, ch) in text.chars().enumerate() {
        grid.lines[0].0[i].0 = ch;
    }
    Msg::Daemon(Event::Screen(grid.diff(None, session).unwrap()))
}

// -- the tree from the daemon ----------------------------------------------

#[test]
fn coming_up_asks_for_the_tree() {
    let mut app = waiting();
    app.send(Msg::Link(LinkEvent::Up));
    assert_eq!(requests(&app), vec![Request::Subscribe]);
}

#[test]
fn the_snapshot_is_the_tree_and_the_first_session_is_shown() {
    let mut app = waiting();
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot { entities: world() }));
    app.draw();

    assert!(app.shows("workflow") && app.shows("first") && app.shows("second"));
    assert_eq!(app.selected_label(), "workflow", "the cursor starts on top");
    assert_eq!(
        attached(&app),
        Some(FIRST),
        "and its first session is shown"
    );
    let inner = app.report.pane_viewport.unwrap();
    assert!(
        requests(&app).contains(&Request::Attach {
            session: FIRST,
            cols: inner.width,
            rows: inner.height,
        }),
        "attached at the size the pane already had: {:?}",
        requests(&app)
    );
}

#[test]
fn the_pane_follows_the_selection_to_another_session() {
    let mut app = connected();
    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "second");
    assert_eq!(attached(&app), Some(SECOND));
    assert!(matches!(
        requests(&app).last(),
        Some(Request::Attach {
            session: SECOND,
            ..
        })
    ));
    assert!(app.shows(" second "), "the border names it");
}

#[test]
fn a_frame_from_the_session_just_left_is_not_drawn() {
    let mut app = connected();
    app.feed(&[Key::Down, Key::Down]);
    app.send(frame_saying(FIRST, "stale"));
    app.send(frame_saying(SECOND, "fresh"));
    app.draw();
    assert!(!app.shows("stale"), "{}", app.dump());
    assert!(app.shows("fresh"));
}

#[test]
fn a_change_keeps_the_selection_and_the_folds() {
    let mut app = connected();
    app.feed(&[Key::Down, Key::Down]);
    app.send(Msg::Daemon(Event::Upserted(session(
        FIRST,
        "first",
        "needs_feedback",
    ))));
    app.draw();
    assert_eq!(app.selected_label(), "second", "the cursor did not move");
    assert!(app.line_containing("first").contains('!'), "{}", app.dump());
}

#[test]
fn a_removed_session_takes_its_pane_with_it() {
    let mut app = connected();
    app.send(Msg::Daemon(Event::Removed(FIRST)));
    app.draw();
    assert!(!app.shows("first"));
    // The selection is still on the project, so the pane moves on to what is
    // left under it.
    assert_eq!(attached(&app), Some(SECOND));
}

// -- losing the daemon -----------------------------------------------------

#[test]
fn a_lost_daemon_is_shown_not_frozen() {
    let mut app = connected();
    app.feed(&[Key::Down, Key::Right]);
    assert!(app.model.pane_locked);

    app.send(Msg::Link(LinkEvent::Down("the daemon went away".into())));
    app.draw();

    assert!(
        !app.model.pane_locked,
        "the keyboard comes back to the tree"
    );
    assert!(app.shows("sessions - offline") || app.shows("sessions · offline"));
    assert!(app.shows("daemon lost"), "{}", app.dump());
    assert!(
        app.line_containing("second").contains('-'),
        "every session reads as disconnected:\n{}",
        app.dump()
    );
    assert_eq!(attached(&app), Some(FIRST), "the last screen stays up");
    app.feed(&[Key::Right]);
    assert!(!app.model.pane_locked, "and nothing can be typed into it");
}

#[test]
fn coming_back_reattaches_the_same_session() {
    let mut app = connected();
    app.feed(&[Key::Down, Key::Down]);
    app.send(Msg::Link(LinkEvent::Down("the daemon went away".into())));
    app.effects.clear();

    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot { entities: world() }));
    app.draw();

    assert_eq!(attached(&app), Some(SECOND));
    let reqs = requests(&app);
    assert_eq!(reqs[0], Request::Subscribe);
    assert!(matches!(
        reqs[1],
        Request::Attach {
            session: SECOND,
            ..
        }
    ));
    assert!(!app.shows("offline"));
    assert!(!app.shows("daemon lost"));
}

#[test]
fn an_action_held_for_a_daemon_that_never_came_back_is_reported() {
    // The other half of what the link does with a request made while it is
    // down: one it kept and could not deliver is news, and it is the same
    // "that did not work" panel as anything else that did not happen, not a
    // second surface of its own.
    let mut app = connected();
    app.send(Msg::Link(LinkEvent::Down("not running".into())));
    app.send(Msg::Link(LinkEvent::Failed(
        "forgetting that project never reached the background process".into(),
    )));
    app.draw();
    assert!(app.shows("that did not work"), "{}", app.dump());
    assert!(app.shows("forgetting that project"), "{}", app.dump());
    assert_eq!(
        app.model.link,
        Link::Down("not running".into()),
        "and it says nothing new about the connection itself"
    );
}

#[test]
fn no_attach_is_asked_for_while_there_is_no_daemon() {
    let mut app = connected();
    app.send(Msg::Link(LinkEvent::Down("not running".into())));
    app.effects.clear();
    app.feed(&[Key::Down, Key::Down]);
    assert!(requests(&app).is_empty());
    assert_eq!(app.model.link, Link::Down("not running".into()));
}

// -- end to end, against a real daemon -------------------------------------

const PATIENCE: Duration = Duration::from_secs(20);

struct Daemon {
    stop: Option<oneshot::Sender<()>>,
    done: tokio::task::JoinHandle<()>,
}

impl Daemon {
    fn start(address: &str) -> Daemon {
        let listener = transport::bind(address).expect("bind");
        let daemon: Arc<wf_daemon::Daemon> = wf_daemon::Daemon::new();
        let cwd = std::env::current_dir().unwrap();
        let project = daemon.add_project(&cwd).expect("a project");
        let shell = if cfg!(windows) {
            wf_daemon::Shell {
                program: "cmd.exe".into(),
                args: vec!["/q".into()],
            }
        } else {
            wf_daemon::Shell {
                program: "/bin/sh".into(),
                args: Vec::new(),
            }
        };
        daemon
            .start_session(project, &shell.name(), &shell.spawn(&cwd))
            .expect("spawn");
        let (stop, stopped) = oneshot::channel::<()>();
        let done = tokio::spawn(wf_daemon::run(listener, daemon, async {
            let _ = stopped.await;
        }));
        Daemon {
            stop: Some(stop),
            done,
        }
    }

    async fn stop(mut self) {
        let _ = self.stop.take().unwrap().send(());
        let _ = (&mut self.done).await;
    }
}

/// The real app and the real link, pumped by hand so the test can look at the
/// screen between messages.
struct Live {
    app: wf_tui::App,
    terminal: Terminal<TestBackend>,
    rx: mpsc::Receiver<Msg>,
    tx: mpsc::Sender<Msg>,
}

impl Live {
    fn start(address: &str) -> Live {
        let (tx, rx) = mpsc::channel(128);
        let outbox = link::spawn(address.to_string(), tx.clone());
        let model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
        Live {
            app: wf_tui::App::new(model).with_outbox(Box::new(outbox)),
            terminal: Terminal::new(TestBackend::new(140, 20)).unwrap(),
            rx,
            tx,
        }
    }

    fn screen(&self) -> String {
        let buffer = self.terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn step(&mut self, msg: Msg) {
        let effects = self.app.handle(msg);
        self.app.apply(effects);
        self.app.draw(&mut self.terminal).unwrap();
        if self.app.resize_due().is_some() {
            self.app.flush_resize();
        }
    }

    async fn keys(&mut self, keys: &[Key]) {
        for &key in keys {
            self.step(Msg::Key(key.into())).await;
        }
    }

    async fn type_line(&mut self, text: &str) {
        for ch in text.chars() {
            self.step(Msg::Key(Key::Char(ch).into())).await;
        }
        self.step(Msg::Key(Key::Enter.into())).await;
    }

    /// Pump messages until `pred` holds for the screen.
    async fn until(&mut self, what: &str, pred: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !pred(&self.screen()) {
            let left = deadline.saturating_duration_since(Instant::now());
            match timeout(left, self.rx.recv()).await {
                Ok(Some(msg)) => self.step(msg).await,
                _ => panic!("never saw {what}:\n{}", self.screen()),
            }
        }
    }
}

#[tokio::test]
async fn the_app_drives_a_real_daemon_and_survives_losing_it() {
    let address = transport::address(&format!("tui-e2e-{}", std::process::id()));

    // No daemon yet: the app says so, and keeps trying.
    let mut live = Live::start(&address);
    live.until("the daemon missing", |s| s.contains("not running"))
        .await;

    // It appears: the tree fills, the shell shows, typing reaches it.
    let daemon = Daemon::start(&address);
    live.until("the shell", |s| {
        s.contains(if cfg!(windows) { "cmd" } else { "sh" })
    })
    .await;
    live.until("a prompt", |s| s.contains('>') || s.contains('$'))
        .await;
    live.keys(&[Key::Down, Key::Right]).await;
    assert!(live.app.model.pane_locked, "{}", live.screen());
    live.type_line("echo e2e-marker").await;
    live.until("the echo", |s| s.matches("e2e-marker").count() >= 2)
        .await;

    // Closing the app leaves the session running: a second app finds it with
    // its screen intact.
    drop(live);
    let mut second = Live::start(&address);
    second
        .until("the same screen", |s| s.matches("e2e-marker").count() >= 2)
        .await;

    // The daemon goes: the app says so rather than freezing.
    daemon.stop().await;
    second
        .until("the loss", |s| {
            s.contains("daemon lost") && s.contains("offline")
        })
        .await;

    // A new one comes up on the same address: the app finds it by itself.
    let daemon = Daemon::start(&address);
    second
        .until("the reconnect", |s| {
            !s.contains("offline")
                && !s.contains("e2e-marker")
                && (s.contains('>') || s.contains('$'))
        })
        .await;
    daemon.stop().await;
    drop(second.tx);
}
