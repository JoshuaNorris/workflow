//! The real loop, driven through a test backend.
//!
//! `run` is generic over the backend precisely so this file drives the same
//! function `main` does rather than a copy of it — the thing most worth knowing
//! about a loop is that it terminates.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use ratatui::backend::{Backend, TestBackend};
use ratatui::Terminal;
use tokio::sync::mpsc;

use wf_core::proto::{EntityId, Request};
use wf_tui::app::RESIZE_DEBOUNCE;
use wf_tui::link::Outbox;
use wf_tui::model::Pane;
use wf_tui::term::RemoteScreen;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{no_modes, run, sample, App, Effect, Key, KeyChord, Model, Msg};

fn app() -> App {
    App::new(Model::new(sample::tree(), Theme::DARK, Caps::ASCII))
}

fn screen(terminal: &Terminal<TestBackend>) -> String {
    let buffer = terminal.backend().buffer();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn it_draws_before_anything_happens_and_leaves_when_asked() {
    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
    let (tx, mut rx) = mpsc::channel(8);
    tx.send(Msg::Key(Key::Down.into())).await.unwrap();
    tx.send(Msg::Key(Key::Esc.into())).await.unwrap();

    let mut app = app();
    run(&mut app, &mut terminal, &mut rx, &mut no_modes)
        .await
        .unwrap();

    let screen = screen(&terminal);
    assert!(
        screen.contains("workflow"),
        "the first frame is drawn before any message arrives:\n{screen}"
    );
}

#[tokio::test]
async fn it_stops_when_the_source_of_messages_goes_away() {
    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
    let (tx, mut rx) = mpsc::channel::<Msg>(8);
    drop(tx);

    // The terminal reader thread dying must end the app rather than leave it
    // waiting on a channel nothing can ever send to.
    run(&mut app(), &mut terminal, &mut rx, &mut no_modes)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_burst_of_messages_all_land_before_it_quits() {
    // Short enough that the sample tree has to scroll.
    let mut terminal = Terminal::new(TestBackend::new(90, 10)).unwrap();
    let (tx, mut rx) = mpsc::channel(64);
    // Faster than the pacer allows frames: the point is that pacing throttles
    // drawing and never drops input.
    for _ in 0..20 {
        tx.send(Msg::Key(Key::Down.into())).await.unwrap();
    }
    tx.send(Msg::Key(Key::Esc.into())).await.unwrap();

    let mut app = app();
    run(&mut app, &mut terminal, &mut rx, &mut no_modes)
        .await
        .unwrap();

    let rows = app.model.tree.rows().len();
    assert_eq!(
        app.model.tree.selected_index(),
        rows - 1,
        "every message must land, however few frames were drawn"
    );
    assert!(app.model.tree.scroll() > 0, "and the view followed it");
}

// -- what the daemon is asked ----------------------------------------------

/// A daemon with nothing behind it: remembers what it was asked.
#[derive(Clone, Default)]
struct Recorder {
    sent: Rc<RefCell<Vec<Request>>>,
}

impl Recorder {
    fn resizes(&self) -> Vec<(u16, u16)> {
        self.sent
            .borrow()
            .iter()
            .filter_map(|r| match r {
                Request::Resize { cols, rows, .. } => Some((*cols, *rows)),
                _ => None,
            })
            .collect()
    }
}

impl Outbox for Recorder {
    fn send(&mut self, req: Request) {
        self.sent.borrow_mut().push(req);
    }
}

const SESSION: EntityId = EntityId(4);
const OPENED_AT: (u16, u16) = (80, 24);

/// A pane attached at `OPENED_AT`, as `update` leaves one after an attach.
fn attached() -> (App, Recorder) {
    let io = Recorder::default();
    let mut pane = Pane::new(SESSION, "sh", RemoteScreen::new(OPENED_AT.0, OPENED_AT.1));
    pane.told = Some(OPENED_AT);
    let model = Model::new(sample::tree(), Theme::DARK, Caps::ASCII).with_pane(pane);
    let app = App::new(model).with_outbox(Box::new(io.clone()));
    (app, io)
}

fn terminal(width: u16, height: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(width, height)).unwrap()
}

fn pane_size(app: &App) -> (u16, u16) {
    app.model.pane.as_ref().unwrap().size()
}

#[test]
fn the_daemon_hears_the_new_size_only_after_the_debounce() {
    let (mut app, io) = attached();
    let before = Instant::now();
    app.draw(&mut terminal(100, 30)).unwrap();

    assert_ne!(pane_size(&app), OPENED_AT, "the screen resized locally");
    assert!(io.resizes().is_empty(), "but the daemon has not heard");
    let due = app.resize_due().expect("a resize is owed");
    assert!(due >= before + RESIZE_DEBOUNCE);

    app.flush_resize();
    assert_eq!(io.resizes(), vec![pane_size(&app)]);
    assert_eq!(app.resize_due(), None);
    assert!(matches!(
        io.sent.borrow()[0],
        Request::Resize {
            session: SESSION,
            ..
        }
    ));
}

#[test]
fn a_drag_sends_one_resize_at_the_size_it_ended() {
    let (mut app, io) = attached();
    let mut term = terminal(100, 30);
    for width in [101, 104, 110, 117, 120] {
        term.backend_mut().resize(width, 30);
        term.resize(ratatui::layout::Rect::new(0, 0, width, 30))
            .unwrap();
        app.draw(&mut term).unwrap();
    }
    app.flush_resize();
    assert_eq!(io.resizes(), vec![pane_size(&app)]);
}

#[test]
fn a_streaming_session_does_not_push_its_own_resize_back() {
    let (mut app, _io) = attached();
    let mut term = terminal(100, 30);
    app.draw(&mut term).unwrap();
    let due = app.resize_due().expect("a resize is owed");

    // Redraws at the same size, as frames stream in. They arrive at the size
    // the daemon still has, which must not count as the pane changing size.
    for _ in 0..5 {
        let grid = wf_core::screen::Grid::blank(OPENED_AT.0, OPENED_AT.1);
        let frame = grid.diff(None, SESSION).unwrap();
        app.handle(Msg::Daemon(wf_core::proto::Event::Screen(frame)));
        app.draw(&mut term).unwrap();
    }
    assert_eq!(app.resize_due(), Some(due), "the deadline did not move");
}

#[test]
fn a_size_that_never_changed_is_never_sent() {
    let (mut app, io) = attached();
    let mut term = terminal(100, 30);
    app.draw(&mut term).unwrap();
    app.flush_resize();
    app.draw(&mut term).unwrap();
    assert_eq!(app.resize_due(), None);
    assert_eq!(io.resizes().len(), 1);
}

#[tokio::test]
async fn what_is_typed_goes_to_the_daemon_addressed_to_the_pane() {
    let (mut app, io) = attached();
    app.model.pane_locked = true;
    let mut term = terminal(100, 30);
    let (tx, mut rx) = mpsc::channel(8);
    tx.send(Msg::Key(Key::Char('x').into())).await.unwrap();
    drop(tx);

    run(&mut app, &mut term, &mut rx, &mut no_modes)
        .await
        .unwrap();

    assert!(io.sent.borrow().contains(&Request::Input {
        session: SESSION,
        data: b"x".to_vec(),
    }));
}

// -- a frame from nothing (T12) --------------------------------------------

#[test]
fn a_repaint_re_asserts_the_modes_and_draws_every_cell_again() {
    let mut app = app();
    let mut term = terminal(90, 24);
    app.draw(&mut term).unwrap();
    assert!(screen(&term).contains("workflow"));

    let asserted = Cell::new(0);
    let mut modes = |_: &mut TestBackend| {
        asserted.set(asserted.get() + 1);
        Ok(())
    };
    app.repaint(&mut term, &mut modes).unwrap();
    assert_eq!(asserted.get(), 0, "nobody asked for one");

    // Something outside the app wiped the host terminal. The renderer still
    // believes every cell it drew is up there, so an ordinary frame has
    // nothing to say and the screen stays blank — which is the case the
    // redraw key exists for.
    term.backend_mut().clear().unwrap();
    app.draw(&mut term).unwrap();
    assert!(
        !screen(&term).contains("workflow"),
        "a diffing renderer redraws nothing it thinks is already there"
    );

    let effects = app.handle(Msg::Key(KeyChord::ctrl(Key::Char('l'))));
    assert!(app.apply(effects), "the redraw key does not end the app");
    app.repaint(&mut term, &mut modes).unwrap();
    app.draw(&mut term).unwrap();

    assert_eq!(asserted.get(), 1, "the modes went out, once");
    assert!(
        screen(&term).contains("workflow"),
        "and the whole frame was painted again:
{}",
        screen(&term)
    );
}

#[test]
fn a_resize_re_asserts_the_modes_too() {
    // The same effect and the same code, from the other side: a resize is the
    // one moment the host tells the app something happened to it.
    let mut app = app();
    let mut term = terminal(90, 24);
    app.draw(&mut term).unwrap();

    let effects = app.handle(Msg::Resize);
    assert!(
        effects.contains(&Effect::Repaint),
        "a resize asks for what the redraw key asks for: {effects:?}"
    );
    app.apply(effects);

    let asserted = Cell::new(0);
    app.repaint(&mut term, &mut |_: &mut TestBackend| {
        asserted.set(asserted.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(asserted.get(), 1);
}

#[tokio::test]
async fn the_loop_is_what_carries_a_repaint_out() {
    // Through `run` rather than by hand, because a repaint nothing in the loop
    // calls is a repaint that never happens on a real terminal.
    let mut term = terminal(90, 24);
    let (tx, mut rx) = mpsc::channel(8);
    tx.send(Msg::Key(KeyChord::ctrl(Key::Char('l'))))
        .await
        .unwrap();
    tx.send(Msg::Key(Key::Esc.into())).await.unwrap();

    let asserted = Cell::new(0);
    let mut modes = |_: &mut TestBackend| {
        asserted.set(asserted.get() + 1);
        Ok(())
    };
    run(&mut app(), &mut term, &mut rx, &mut modes)
        .await
        .unwrap();
    assert_eq!(asserted.get(), 1, "the loop put the terminal back");
}
