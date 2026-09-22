//! The real loop, driven through a test backend.
//!
//! `run` is generic over the backend precisely so this file drives the same
//! function `main` does rather than a copy of it — the thing most worth knowing
//! about a loop is that it terminates.

use ratatui::backend::TestBackend;
use ratatui::Terminal;
use tokio::sync::mpsc;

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
