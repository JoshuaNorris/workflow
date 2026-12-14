//! Projects on another machine (M3.21), end to end on one machine.
//!
//! Two real daemons in this process, on two test instances: one plays this
//! machine's, the other plays the host's. The app reaches the first through
//! its ordinary link and the second the way it reaches a real host — a child
//! process running `wf-daemon relay`, its stdin and stdout the connection —
//! with only ssh left out of the command line. Both lists show in one tree,
//! typing reaches the host's shell, and the host going away and coming back
//! leaves this machine's project untouched.
//!
//! What this cannot show: ssh itself (its options, its stderr, a network
//! pulled), and anything about the daemon on Linux. Those are the live run.

mod harness;

#[path = "support/daemon_bin.rs"]
mod daemon_bin;

use std::sync::Arc;
use std::time::Duration;

use ratatui::backend::TestBackend;
use ratatui::Terminal;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{timeout, Instant};

use wf_core::proto::Event;
use wf_core::transport;
use wf_tui::hosts::ids::{host_of, tag};
use wf_tui::hosts::remote::{self, Dial};
use wf_tui::hosts::route::Router;
use wf_tui::link::{self, Outbox};
use wf_tui::model::tree::TreeBuilder;
use wf_tui::model::Link;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{harness as statuses, Key, Model, Msg};

const PATIENCE: Duration = Duration::from_secs(30);

struct Daemon {
    stop: Option<oneshot::Sender<()>>,
    done: tokio::task::JoinHandle<()>,
}

impl Daemon {
    /// A daemon on `address` holding one project, the current directory, with
    /// one shell in it called `shell`.
    fn start(address: &str, shell: &str) -> Daemon {
        let listener = transport::bind(address).expect("bind");
        let daemon: Arc<wf_daemon::Daemon> = wf_daemon::Daemon::new();
        let cwd = std::env::current_dir().unwrap();
        let project = daemon.add_project(&cwd).expect("a project");
        let program = if cfg!(windows) {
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
            .start_session(project, shell, &program.spawn(&cwd))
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

struct Live {
    app: wf_tui::App,
    terminal: Terminal<TestBackend>,
    rx: mpsc::Receiver<Msg>,
}

impl Live {
    /// The app as `main` wires it with a hosts file naming one host, `box`,
    /// whose "ssh" is the relay run directly.
    fn start(local: &str, remote_instance: &str, relay: &std::path::Path) -> Live {
        let (tx, rx) = mpsc::channel(256);
        let here = link::spawn(local.to_string(), tx.clone());
        let dial = Dial {
            program: relay.display().to_string(),
            args: vec!["relay".into()],
            env: vec![("WORKFLOW_INSTANCE".into(), remote_instance.into())],
        };
        let there = remote::spawn(1, "box".into(), dial, tx);
        let router = Router::new(
            Box::new(here),
            vec![("box".to_string(), Box::new(there) as Box<dyn Outbox>)],
        );
        let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
        model.world.set_hosts(&["box".to_string()]);
        Live {
            app: wf_tui::App::new(model).with_outbox(Box::new(router)),
            terminal: Terminal::new(TestBackend::new(140, 20)).unwrap(),
            rx,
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

    async fn key(&mut self, key: Key) {
        self.step(Msg::Key(key.into())).await;
    }

    async fn type_line(&mut self, text: &str) {
        for ch in text.chars() {
            self.key(Key::Char(ch)).await;
        }
        self.key(Key::Enter).await;
    }

    fn selected(&self) -> String {
        let tree = &self.app.model.tree;
        tree.node(tree.selected()).label.clone()
    }

    /// Pump messages until `pred` holds for the app.
    async fn until(&mut self, what: &str, pred: impl Fn(&Live) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !pred(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            match timeout(left, self.rx.recv()).await {
                Ok(Some(msg)) => self.step(msg).await,
                _ => panic!("never saw {what}:\n{}", self.screen()),
            }
        }
    }

    /// The status the tree draws for the row labelled `label`.
    fn status_of(&self, label: &str) -> Option<&'static str> {
        self.app
            .model
            .tree
            .rows()
            .iter()
            .find(|r| r.label == label)
            .and_then(|r| r.status)
    }
}

#[tokio::test]
async fn a_host_s_projects_list_beside_this_machine_s_and_come_and_go_on_their_own() {
    let relay = daemon_bin::build_daemon();
    let pid = std::process::id();
    let local = transport::address(&format!("tui-remote-here-{pid}"));
    let remote_instance = format!("tui-remote-there-{pid}");
    let remote = transport::address(&remote_instance);

    // This machine's first: with nothing answering, its link would start one.
    let here = Daemon::start(&local, "here-shell");
    let there = Daemon::start(&remote, "far-shell");
    let mut live = Live::start(&local, &remote_instance, &relay);

    // Both lists, in one tree, the host's marked as the host's.
    live.until("both machines' rows", |l| {
        let s = l.screen();
        s.contains("here-shell") && s.contains("far-shell") && s.contains("@box")
    })
    .await;

    // Onto the host's shell: its screen comes over the relay, and typing
    // reaches it.
    for _ in 0..8 {
        if live.selected() == "far-shell" {
            break;
        }
        live.key(Key::Down).await;
    }
    assert_eq!(live.selected(), "far-shell", "{}", live.screen());
    let far = live.app.model.pane.as_ref().map(|p| p.session);
    assert!(
        far.is_some_and(|s| host_of(s.0) == 1),
        "the pane shows the host's session: {far:?}"
    );
    live.until("the host's prompt", |l| {
        let s = l.screen();
        s.contains('>') || s.contains('$')
    })
    .await;
    live.key(Key::Right).await;
    assert!(live.app.model.pane_locked, "{}", live.screen());
    live.type_line("echo far-marker").await;
    live.until("the echo from the host", |l| {
        l.screen().matches("far-marker").count() >= 2
    })
    .await;

    // The host goes: its rows say so, the keyboard comes back, and this
    // machine's session is not touched.
    there.stop().await;
    live.until("the host unreachable", |l| {
        l.screen().contains("(unreachable)")
    })
    .await;
    assert!(!live.app.model.pane_locked);
    assert_eq!(live.status_of("far-shell"), Some(statuses::DISCONNECTED));
    assert_ne!(live.status_of("here-shell"), Some(statuses::DISCONNECTED));
    assert_eq!(
        live.app.model.link,
        Link::Up,
        "this machine's link never noticed"
    );
    assert!(
        live.screen().contains("box"),
        "the pane says which machine: {}",
        live.screen()
    );

    // It comes back on the same address, and so do its rows.
    let there = Daemon::start(&remote, "far-shell-again");
    live.until("the host back", |l| {
        let s = l.screen();
        !s.contains("(unreachable)") && s.contains("far-shell-again")
    })
    .await;
    assert_ne!(live.status_of("here-shell"), Some(statuses::DISCONNECTED));

    there.stop().await;
    here.stop().await;
}

/// Without the processes: what the app does with a host's word, fed straight
/// in, for the cases the end-to-end run does not reach.
#[test]
fn a_host_s_snapshot_and_link_are_its_own() {
    use wf_core::proto::{Entity, EntityId, Project, Session};

    let project = |id: u64, name: &str| {
        Entity::Project(Project {
            id: EntityId(id),
            name: name.into(),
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
    };
    let session = |id: u64, parent: u64, name: &str| {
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
    };
    let tagged = |e: Entity| match wf_tui::hosts::ids::tag_event(Event::Upserted(e), 1) {
        Event::Upserted(e) => e,
        _ => unreachable!(),
    };

    let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    model.world.set_hosts(&["box".to_string()]);
    let mut app = harness::App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![project(1, "here"), session(2, 1, "near")],
    }));
    app.draw();
    assert!(app.shows("@box (connecting)"), "{}", app.dump());

    app.send(Msg::HostLink(1, LinkEvent::Up));
    app.send(Msg::HostDaemon(
        1,
        Event::Snapshot {
            entities: vec![tagged(project(1, "there")), tagged(session(2, 1, "far"))],
        },
    ));
    app.draw();
    assert!(app.shows("there @box"), "{}", app.dump());
    assert!(app.shows("near"), "{}", app.dump());

    // The host's word on its own rows changes only those.
    app.send(Msg::HostDaemon(1, Event::Removed(tag(EntityId(2), 1))));
    app.draw();
    assert!(!app.shows("far"), "{}", app.dump());
    assert!(app.shows("near"), "{}", app.dump());

    // The host failing to hear a chosen action is said like any other.
    app.send(Msg::HostLink(
        1,
        LinkEvent::Failed(
            "archiving that conversation never reached the background process".into(),
        ),
    ));
    app.draw();
    assert!(app.shows("that did not work"), "{}", app.dump());
}

/// A machine's line under the list, and its remembered rows before it answers
/// (M3.26).
#[test]
fn a_box_is_listed_from_memory_and_its_line_says_where_it_stands() {
    use wf_core::proto::{Entity, EntityId, Project, Session};
    use wf_tui::model::world::Remembered;

    let project = |id: u64, name: &str| {
        Entity::Project(Project {
            id: EntityId(id),
            name: name.into(),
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
    };
    let session = |id: u64, parent: u64, name: &str| {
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
    };

    let mut model = Model::new(TreeBuilder::new().build(), Theme::DARK, Caps::ASCII);
    model.world.set_hosts(&["box".to_string()]);
    model.world.recall_host(
        1,
        Remembered {
            entities: vec![project(1, "there"), session(2, 1, "far")],
            order: vec![EntityId(1)],
        },
    );
    model.rebuild_tree();
    let mut app = harness::App::with_model(model, 110, 24);
    app.send(Msg::Link(LinkEvent::Up));
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![project(1, "here")],
    }));
    app.draw();
    assert!(app.shows("there @box (connecting)"), "{}", app.dump());
    assert!(app.shows("far"), "{}", app.dump());
    assert!(app.shows("-- machines"), "{}", app.dump());
    assert!(
        app.line_containing("o box").contains("connecting"),
        "{}",
        app.dump()
    );

    app.send(Msg::HostLink(1, LinkEvent::Up));
    app.send(Msg::HostDaemon(
        1,
        Event::Snapshot {
            entities: vec![match wf_tui::hosts::ids::tag_event(
                Event::Upserted(project(1, "there")),
                1,
            ) {
                Event::Upserted(e) => e,
                _ => unreachable!(),
            }],
        },
    ));
    app.draw();
    assert!(!app.shows("(connecting)"), "{}", app.dump());
    assert!(
        app.line_containing("* box").contains("connected"),
        "{}",
        app.dump()
    );

    app.send(Msg::HostLink(1, LinkEvent::Down("Connection reset".into())));
    app.draw();
    assert!(
        app.line_containing("o box").contains("reconnecting"),
        "{}",
        app.dump()
    );
}
