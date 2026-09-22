//! The real loop, driven through a test backend.
//!
//! `run` is generic over the backend precisely so this file drives the same
//! function `main` does rather than a copy of it — the thing most worth knowing
//! about a loop is that it terminates.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use ratatui::backend::TestBackend;
use ratatui::Terminal;
use tokio::sync::mpsc;

use wf_tui::app::RESIZE_DEBOUNCE;
use wf_tui::model::Pane;
use wf_tui::term::{LocalScreen, PaneIo};
use wf_tui::theme::{Caps, Theme};
use wf_tui::{run, sample, App, Key, Model, Msg};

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
    run(&mut app, &mut terminal, &mut rx).await.unwrap();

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
    run(&mut app(), &mut terminal, &mut rx).await.unwrap();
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
    run(&mut app, &mut terminal, &mut rx).await.unwrap();

    let rows = app.model.tree.rows().len();
    assert_eq!(
        app.model.tree.selected_index(),
        rows - 1,
        "every message must land, however few frames were drawn"
    );
    assert!(app.model.tree.scroll() > 0, "and the view followed it");
}

// -- the pane's PTY --------------------------------------------------------

/// A PTY with nothing behind it: remembers what it was asked to do.
#[derive(Clone, Default)]
struct Recorder {
    writes: Rc<RefCell<Vec<u8>>>,
    resizes: Rc<RefCell<Vec<(u16, u16)>>>,
}

impl PaneIo for Recorder {
    fn write(&mut self, bytes: &[u8]) {
        self.writes.borrow_mut().extend_from_slice(bytes);
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.resizes.borrow_mut().push((cols, rows));
    }
}

const OPENED_AT: (u16, u16) = (80, 24);

fn with_pty() -> (App, Recorder) {
    let io = Recorder::default();
    let model = Model::new(sample::tree(), Theme::DARK, Caps::ASCII)
        .with_pane(Pane::new("sh", LocalScreen::new(OPENED_AT.0, OPENED_AT.1)));
    let app = App::new(model).with_pane_io(Box::new(io.clone()), OPENED_AT);
    (app, io)
}

fn terminal(width: u16, height: u16) -> Terminal<TestBackend> {
    Terminal::new(TestBackend::new(width, height)).unwrap()
}

fn pane_size(app: &App) -> (u16, u16) {
    app.model.pane.as_ref().unwrap().size()
}

#[test]
fn the_child_hears_its_new_size_only_after_the_debounce() {
    let (mut app, io) = with_pty();
    let before = Instant::now();
    app.draw(&mut terminal(100, 30)).unwrap();

    assert_ne!(pane_size(&app), OPENED_AT, "the screen resized locally");
    assert!(
        io.resizes.borrow().is_empty(),
        "but the child has not heard"
    );
    let due = app.resize_due().expect("a resize is owed");
    assert!(due >= before + RESIZE_DEBOUNCE);

    app.flush_resize();
    assert_eq!(*io.resizes.borrow(), vec![pane_size(&app)]);
    assert_eq!(app.resize_due(), None);
}

#[test]
fn a_drag_sends_one_resize_at_the_size_it_ended() {
    let (mut app, io) = with_pty();
    let mut term = terminal(100, 30);
    for width in [101, 104, 110, 117, 120] {
        term.backend_mut().resize(width, 30);
        term.resize(ratatui::layout::Rect::new(0, 0, width, 30))
            .unwrap();
        app.draw(&mut term).unwrap();
    }
    app.flush_resize();
    assert_eq!(*io.resizes.borrow(), vec![pane_size(&app)]);
}

#[test]
fn a_streaming_child_does_not_push_its_own_resize_back() {
    let (mut app, _io) = with_pty();
    let mut term = terminal(100, 30);
    app.draw(&mut term).unwrap();
    let due = app.resize_due().expect("a resize is owed");

    // Redraws at the same size, as output streams in.
    for _ in 0..5 {
        app.handle(Msg::PaneOutput(
            b"tick
"
            .to_vec(),
        ));
        app.draw(&mut term).unwrap();
    }
    assert_eq!(app.resize_due(), Some(due), "the deadline did not move");
}

#[test]
fn a_size_that_never_changed_is_never_sent() {
    let (mut app, io) = with_pty();
    let mut term = terminal(100, 30);
    app.draw(&mut term).unwrap();
    app.flush_resize();
    app.draw(&mut term).unwrap();
    assert_eq!(app.resize_due(), None);
    assert_eq!(io.resizes.borrow().len(), 1);
}

#[tokio::test]
async fn the_loop_sends_the_emulators_answers_back_to_the_child() {
    let (mut app, io) = with_pty();
    let mut term = terminal(100, 30);
    let (tx, mut rx) = mpsc::channel(8);
    tx.send(Msg::PaneOutput(b"[6n".to_vec())).await.unwrap();
    tx.send(Msg::Key(Key::Esc.into())).await.unwrap();

    run(&mut app, &mut term, &mut rx).await.unwrap();

    assert_eq!(*io.writes.borrow(), b"[1;1R".to_vec());
}

#[tokio::test]
async fn the_loop_delivers_the_debounced_resize_by_itself() {
    let (mut app, io) = with_pty();
    let mut term = terminal(100, 30);
    let (tx, mut rx) = mpsc::channel(8);

    // Quit only once the debounce has certainly run out, and keep the
    // channel open until then so the loop is waiting rather than finished.
    let quit = tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(RESIZE_DEBOUNCE * 3 + std::time::Duration::from_millis(50)).await;
        quit.send(Msg::Key(Key::Esc.into())).await.unwrap();
    });
    drop(tx);
    run(&mut app, &mut term, &mut rx).await.unwrap();

    assert_eq!(*io.resizes.borrow(), vec![pane_size(&app)]);
}
