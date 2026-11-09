//! The daemon end to end, over the real socket: a client says hello, gets the
//! tree, attaches to a real shell, types into it and sees the result — then
//! goes away, and a second client finds the same shell with its screen intact.
//!
//! Each test runs its own daemon on its own instance name, so none of them
//! meets the everyday daemon or each other.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::timeout;

use wf_core::codec;
use wf_core::proto::{Entity, EntityId, Event, Request};
use wf_core::screen::Grid;
use wf_core::transport::{self, ClientStream};
use wf_core::WIRE_FINGERPRINT;
use wf_daemon::{run, Daemon, Shell};

const PATIENCE: Duration = Duration::from_secs(20);

/// A daemon on a fresh instance, holding one project and one `shell`.
/// Dropping the returned sender stops it.
fn start(test: &str, shell: Shell) -> (String, oneshot::Sender<()>) {
    let name = transport::address(&format!("{test}-{}", std::process::id()));
    let listener = transport::bind(&name).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let cwd = std::env::current_dir().unwrap();
    let project = daemon.add_project(&cwd).expect("a project");
    daemon
        .start_session(project, &shell.name(), &shell.spawn(Path::new(&cwd)))
        .expect("spawn");
    let (stop, stopped) = oneshot::channel::<()>();
    tokio::spawn(run(listener, daemon, async {
        let _ = stopped.await;
    }));
    (name, stop)
}

fn interactive() -> Shell {
    if cfg!(windows) {
        Shell {
            program: "cmd.exe".into(),
            args: vec!["/q".into()],
        }
    } else {
        Shell {
            program: "/bin/sh".into(),
            args: Vec::new(),
        }
    }
}

struct Client {
    stream: ClientStream,
    grid: Grid,
}

impl Client {
    async fn connect(name: &str) -> Client {
        let mut stream = transport::connect(name).await.expect("connect");
        codec::write(
            &mut stream,
            &Request::Hello {
                fingerprint: WIRE_FINGERPRINT,
            },
        )
        .await
        .unwrap();
        let mut client = Client {
            stream,
            grid: Grid::blank(1, 1),
        };
        assert!(matches!(client.next().await, Event::Welcome { .. }));
        client
    }

    async fn send(&mut self, req: Request) {
        codec::write(&mut self.stream, &req).await.unwrap();
    }

    async fn next(&mut self) -> Event {
        let event = timeout(PATIENCE, codec::read::<_, Event>(&mut self.stream))
            .await
            .expect("an event in time")
            .expect("a readable frame")
            .expect("the daemon is still there");
        if let Event::Screen(frame) = &event {
            self.grid.apply(frame);
        }
        event
    }

    /// The first session in the snapshot.
    async fn subscribe(&mut self) -> EntityId {
        self.subscribe_with_status().await.0
    }

    /// The first session in the snapshot, and its status there.
    async fn subscribe_with_status(&mut self) -> (EntityId, String) {
        self.send(Request::Subscribe).await;
        loop {
            if let Event::Snapshot { entities } = self.next().await {
                return entities
                    .into_iter()
                    .find_map(|e| match e {
                        Entity::Session(s) => Some((s.id, s.status)),
                        _ => None,
                    })
                    .expect("a session in the snapshot");
            }
        }
    }

    fn text(&self) -> String {
        self.grid
            .lines
            .iter()
            .map(|l| l.0.iter().map(|c| c.0).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Read until the screen shows `needle` at least `times` times.
    async fn until_shown(&mut self, needle: &str, times: usize) {
        timeout(PATIENCE, async {
            while self.text().matches(needle).count() < times {
                self.next().await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{needle:?} never shown {times}x:\n{}", self.text()));
    }
}

#[tokio::test]
async fn a_client_types_into_a_real_shell_and_sees_the_answer() {
    let (name, _stop) = start("typing", interactive());
    let mut client = Client::connect(&name).await;
    let session = client.subscribe().await;
    client
        .send(Request::Attach {
            session,
            cols: 120,
            rows: 12,
        })
        .await;

    client
        .send(Request::Input {
            session,
            data: b"echo typed-marker\r".to_vec(),
        })
        .await;
    // Once as typed, once as printed.
    client.until_shown("typed-marker", 2).await;
    assert_eq!((client.grid.cols, client.grid.rows), (120, 12));
}

#[tokio::test]
async fn a_second_client_finds_the_same_shell_with_its_screen() {
    let (name, _stop) = start("reattach", interactive());

    let mut first = Client::connect(&name).await;
    let session = first.subscribe().await;
    first
        .send(Request::Attach {
            session,
            cols: 120,
            rows: 12,
        })
        .await;
    first
        .send(Request::Input {
            session,
            data: b"echo still-here\r".to_vec(),
        })
        .await;
    first.until_shown("still-here", 2).await;
    drop(first);

    let mut second = Client::connect(&name).await;
    assert_eq!(second.subscribe().await, session, "the same session");
    second
        .send(Request::Attach {
            session,
            cols: 120,
            rows: 12,
        })
        .await;
    second.until_shown("still-here", 2).await;
}

#[tokio::test]
async fn lines_scrolled_off_the_screen_can_be_asked_for_by_number() {
    let (name, _stop) = start("history", interactive());
    let mut client = Client::connect(&name).await;
    let session = client.subscribe().await;
    client
        .send(Request::Attach {
            session,
            cols: 80,
            rows: 6,
        })
        .await;
    let count = if cfg!(windows) {
        b"for /l %i in (1,1,30) do @echo row-%i\r".to_vec()
    } else {
        // Typed before the prompt is up, the tty's echo lands a line above
        // it and the first row shares a line with the prompt.
        client.until_shown("$ ", 1).await;
        b"for i in $(seq 1 30); do echo row-$i; done\r".to_vec()
    };
    client
        .send(Request::Input {
            session,
            data: count,
        })
        .await;
    client.until_shown("row-30", 1).await;
    assert!(
        !client.text().lines().any(|l| l.trim_end() == "row-1"),
        "row-1 has scrolled off"
    );

    let top = client.grid.history.top;
    client
        .send(Request::History {
            session,
            from: 0,
            count: 200,
        })
        .await;
    let (from, lines) = timeout(PATIENCE, async {
        loop {
            if let Event::History { from, lines, .. } = client.next().await {
                return (from, lines);
            }
        }
    })
    .await
    .expect("an answer");
    let text: Vec<String> = lines
        .iter()
        .map(|l| {
            l.0.iter()
                .map(|c| c.0)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect();
    assert_eq!(from, client.grid.history.oldest);
    assert!(
        from + lines.len() as u64 >= top,
        "everything above the grid"
    );
    assert!(text.iter().any(|t| t == "row-1"), "{text:#?}");
}

#[tokio::test]
async fn an_exit_reaches_the_tree_and_the_attached_screen() {
    let marker = "bye-from-the-shell";
    let shell = if cfg!(windows) {
        Shell {
            program: "cmd.exe".into(),
            args: vec!["/c".into(), format!("echo {marker}")],
        }
    } else {
        Shell {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("echo {marker}")],
        }
    };
    let (name, _stop) = start("exit", shell);
    let mut client = Client::connect(&name).await;
    // The child may be gone before the snapshot is taken, in which case the
    // snapshot is where its status shows.
    let (session, first_status) = client.subscribe_with_status().await;
    client
        .send(Request::Attach {
            session,
            cols: 120,
            rows: 12,
        })
        .await;

    let mut status = Some(first_status).filter(|s| s != "fresh");
    let mut code = None;
    timeout(PATIENCE, async {
        while status.is_none() || code.is_none() {
            match client.next().await {
                Event::Upserted(Entity::Session(s)) if s.id == session => status = Some(s.status),
                Event::Exited {
                    session: s,
                    code: c,
                } if s == session => code = Some(c),
                _ => {}
            }
        }
    })
    .await
    .expect("the exit is reported");
    assert_eq!(status.as_deref(), Some("terminated"));
    assert_eq!(code, Some(Some(0)));
    client.until_shown(marker, 1).await;
}

#[tokio::test]
async fn a_client_from_another_build_is_told_so_and_let_go() {
    let (name, _stop) = start("mismatch", interactive());
    let mut stream = transport::connect(&name).await.unwrap();
    codec::write(
        &mut stream,
        &Request::Hello {
            fingerprint: WIRE_FINGERPRINT ^ 1,
        },
    )
    .await
    .unwrap();
    let event = codec::read::<_, Event>(&mut stream).await.unwrap();
    assert_eq!(
        event,
        Some(Event::Incompatible {
            daemon_fingerprint: WIRE_FINGERPRINT
        })
    );
    let after = timeout(PATIENCE, codec::read::<_, Event>(&mut stream)).await;
    assert!(
        matches!(after, Ok(Ok(None)) | Ok(Err(_))),
        "and the connection closes"
    );
}

#[tokio::test]
async fn a_folder_is_added_over_the_wire_and_the_second_ask_says_it_is_already_there() {
    let (name, _stop) = start("add", interactive());
    let mut client = Client::connect(&name).await;
    client.send(Request::Subscribe).await;
    let folder = std::env::temp_dir().join(format!("wf-add-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.display().to_string();

    client
        .send(Request::AddProject {
            path: path.clone(),
            agent: String::new(),
        })
        .await;
    let added = timeout(PATIENCE, async {
        loop {
            match client.next().await {
                Event::Added { project } => return project,
                Event::Error { message } => panic!("{message}"),
                _ => {}
            }
        }
    })
    .await
    .expect("the project is added");

    client
        .send(Request::AddProject {
            path,
            agent: String::new(),
        })
        .await;
    let told = timeout(PATIENCE, async {
        loop {
            match client.next().await {
                Event::Error { message } => return message,
                Event::Added { .. } => panic!("it made a second one"),
                _ => {}
            }
        }
    })
    .await
    .expect("an answer");
    assert!(told.contains("already in the list"), "{told}");

    // And forgetting it takes the row away for everyone watching.
    client
        .send(Request::Forget {
            project: added,
            put_away: false,
        })
        .await;
    timeout(PATIENCE, async {
        loop {
            if let Event::Removed(id) = client.next().await {
                if id == added {
                    return;
                }
            }
        }
    })
    .await
    .expect("the row goes");
}

#[tokio::test]
async fn a_client_can_ask_the_daemon_to_stop_before_it_has_even_said_hello() {
    // The case this exists for: a client built against a newer wire has just
    // been refused, and the only thing left it can usefully say is "stop".
    let name = transport::address(&format!("shutdown-{}", std::process::id()));
    let listener = transport::bind(&name).expect("bind");
    let daemon: Arc<Daemon> = Daemon::new();
    let cwd = std::env::current_dir().unwrap();
    let project = daemon.add_project(&cwd).expect("a project");
    daemon
        .start_session(project, "shell", &interactive().spawn(Path::new(&cwd)))
        .expect("spawn");
    let served = tokio::spawn(run(listener, daemon, std::future::pending()));

    let mut stream = transport::connect(&name).await.unwrap();
    codec::write(&mut stream, &Request::Shutdown).await.unwrap();

    timeout(PATIENCE, served)
        .await
        .expect("it stops")
        .expect("without panicking");
    // And the socket is free for the daemon that replaces it.
    transport::bind(&name).expect("the name is free again");
}

/// The M2.5 line: a session that has ended can be started again, and what the
/// client gets is a row of its own rather than the old one silently holding a
/// different process.
#[tokio::test]
async fn a_session_that_has_ended_is_started_again_as_a_row_of_its_own() {
    let marker = "ran-again";
    let shell = if cfg!(windows) {
        Shell {
            program: "cmd.exe".into(),
            args: vec!["/c".into(), format!("echo {marker}")],
        }
    } else {
        Shell {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("echo {marker}")],
        }
    };
    let (name, _stop) = start("again", shell);
    let mut client = Client::connect(&name).await;
    let (first, status) = client.subscribe_with_status().await;
    // It is a one-line program; it may be gone already.
    if status != "terminated" {
        timeout(PATIENCE, async {
            loop {
                if let Event::Exited { session, .. } = client.next().await {
                    if session == first {
                        return;
                    }
                }
            }
        })
        .await
        .expect("the first run ends");
    }

    client.send(Request::StartAgain { session: first }).await;
    let second = timeout(PATIENCE, async {
        loop {
            if let Event::Started { session } = client.next().await {
                return session;
            }
        }
    })
    .await
    .expect("it is started again");
    assert_ne!(second, first, "a row of its own, not the old one back");

    // The same program, really run again: its output is on the new screen.
    client
        .send(Request::Attach {
            session: second,
            cols: 120,
            rows: 12,
        })
        .await;
    client.until_shown(marker, 1).await;

    // And the old row cannot be started again a second time: what it took to
    // run went with the session that has it.
    client.send(Request::StartAgain { session: first }).await;
    let refused = timeout(PATIENCE, async {
        loop {
            if let Event::Error { message } = client.next().await {
                return message;
            }
        }
    })
    .await
    .expect("and is told why");
    assert!(refused.contains("nothing is known"), "{refused}");
}

/// **A child that has stopped reading must not stop the daemon** (T4).
///
/// The write to a PTY is a blocking one and the daemon's runtime is a single
/// thread, so a write made on that thread stops every connection the daemon
/// has, not only the one that asked for it. The claim this pins is the whole
/// of the fix: eight megabytes aimed at a child that reads none of them, and
/// somebody else's question answered anyway.
///
/// It needs the daemon on a runtime of its own to say anything at all. Every
/// other test here shares the test's runtime with it, which would hide the bug
/// twice over — a stalled runtime cannot run the timeout that would catch it.
#[tokio::test]
async fn a_child_that_stopped_reading_does_not_stop_the_daemon() {
    let (name, _stop) = start_apart("deaf-child", deaf());
    let mut typist = Client::connect(&name).await;
    let session = typist.subscribe().await;

    // Twenty-four megabytes, because a pseudoconsole buffers the first few
    // for a child taking none of them and the point is the write *after*
    // that — the one that does not come back. On a task of its own, since
    // without the fix the daemon stops reading this socket too and the sends
    // themselves never finish.
    let typing = tokio::spawn(async move {
        for _ in 0..3 {
            typist
                .send(Request::Input {
                    session,
                    data: vec![b'x'; 8 * 1024 * 1024],
                })
                .await;
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Now someone else asks the daemon for the tree. Five seconds is a
    // thousand times longer than it takes when nothing is in the way.
    let answered = timeout(Duration::from_secs(5), async {
        let mut other = Client::connect(&name).await;
        other.subscribe().await
    })
    .await;
    typing.abort();
    assert!(
        answered.is_ok(),
        "the daemon was still stalled on a write to a child that is not reading"
    );
}

/// A session whose child never reads a byte of its input: what a program that
/// has stopped listening looks like from the outside.
fn deaf() -> Shell {
    if cfg!(windows) {
        Shell {
            program: "powershell.exe".into(),
            args: vec![
                "-NoProfile".into(),
                "-Command".into(),
                "Start-Sleep -Seconds 60".into(),
            ],
        }
    } else {
        Shell {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "sleep 60".into()],
        }
    }
}

/// A daemon on a single-threaded runtime of its own, which is the shape the
/// real one runs in (`main` is `flavor = "current_thread"`). Dropping the
/// returned sender stops it.
///
/// Worth the extra thread for one test: what it makes possible is stalling the
/// daemon's runtime without stalling the test that is watching for it.
fn start_apart(test: &str, shell: Shell) -> (String, oneshot::Sender<()>) {
    let name = transport::address(&format!("{test}-{}", std::process::id()));
    let (stop, stopped) = oneshot::channel::<()>();
    let (ready, listening) = std::sync::mpsc::channel::<()>();
    let at = name.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(async move {
            let listener = transport::bind(&at).expect("bind");
            let daemon: Arc<Daemon> = Daemon::new();
            let cwd = std::env::current_dir().expect("a working directory");
            let project = daemon.add_project(&cwd).expect("a project");
            daemon
                .start_session(project, &shell.name(), &shell.spawn(Path::new(&cwd)))
                .expect("spawn");
            ready.send(()).expect("the test is waiting to hear this");
            run(listener, daemon, async {
                let _ = stopped.await;
            })
            .await;
        });
    });
    listening.recv().expect("a daemon listening");
    (name, stop)
}
