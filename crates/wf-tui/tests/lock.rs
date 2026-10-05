//! The pane lock: Enter on a session gives the shell the keyboard, every key
//! then goes to it spelled the way it asked, and Alt+Left always gets you back.
//!
//! Plus the paste that goes with it (X4): one message in, one write out, marked
//! as a paste only for a child that asked.

mod harness;

use harness::{pane, App, SESSION};

use wf_core::proto::Event;
use wf_tui::input::route::HATCH;
use wf_tui::model::Link;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, Effect, Key, KeyChord, Model, Msg};

fn with_pane() -> App {
    let model = Model::new(sample::tree(), Theme::DARK, Caps::ASCII).with_pane(pane("pwsh"));
    App::with_model(model, 110, 24)
}

/// The first session in the sample tree, "m3.1 the tree": project, worktree,
/// then it.
fn on_a_session(app: &mut App) {
    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "m3.1 the tree");
}

fn writes(app: &App) -> Vec<Vec<u8>> {
    app.effects
        .iter()
        .filter_map(|e| match e {
            Effect::PaneWrite(bytes) => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

// -- getting in ------------------------------------------------------------

#[test]
fn right_on_a_session_locks_the_pane() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    assert!(app.model.pane_locked);
}

#[test]
fn enter_does_nothing_on_a_session_now() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Enter]);
    assert!(!app.model.pane_locked, "Right goes in; Enter is unbound");
}

#[test]
fn right_on_a_folded_folder_unfolds_it() {
    let mut app = with_pane();
    assert_eq!(app.selected_label(), "workflow");
    app.feed(&[Key::Left]);
    let folded = app.model.tree.rows().len();
    app.feed(&[Key::Right]);
    assert!(!app.model.pane_locked, "a project has no pane to type into");
    assert!(app.model.tree.rows().len() > folded, "it unfolded instead");
}

#[test]
fn space_folds_and_never_locks() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Char(' ')]);
    assert!(!app.model.pane_locked);
}

#[test]
fn an_exited_pane_cannot_be_locked() {
    let mut app = with_pane();
    app.send(Msg::Daemon(Event::Exited {
        session: SESSION,
        code: Some(0),
    }));
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    assert!(!app.model.pane_locked, "nothing left to type into");
}

#[test]
fn with_the_daemon_gone_the_pane_cannot_be_locked() {
    let mut app = with_pane();
    app.model.link = Link::Down("the daemon went away".into());
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    assert!(!app.model.pane_locked, "keys would go nowhere");
}

#[test]
fn without_a_pane_enter_on_a_session_does_nothing() {
    let mut app = App::new(110, 24);
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    assert!(!app.model.pane_locked);
}

// -- while locked ----------------------------------------------------------

#[test]
fn typing_reaches_the_shell_as_bytes() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    app.feed(&[Key::Char('l'), Key::Char('s'), Key::Enter]);
    assert_eq!(
        writes(&app),
        vec![b"l".to_vec(), b"s".to_vec(), b"\r".to_vec()]
    );
}

#[test]
fn esc_and_the_arrows_belong_to_the_shell_while_locked() {
    // Esc quits from the tree. Inside the pane it is vim's key, and quitting
    // the whole app from inside an editor would be the worst possible surprise.
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    app.feed(&[Key::Esc, Key::Up]);
    assert!(!app.quit_requested());
    assert_eq!(app.selected_label(), "m3.1 the tree", "the tree stayed put");
    assert_eq!(writes(&app), vec![vec![0x1b], b"\x1b[A".to_vec()]);
}

#[test]
fn arrows_follow_the_childs_cursor_mode() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    // DECCKM on, as vim and less set it.
    app.output("\x1b[?1h");
    app.feed(&[Key::Up]);
    assert_eq!(writes(&app).last().unwrap(), b"\x1bOA");
}

#[test]
fn ctrl_c_is_a_key_for_the_shell_not_an_exit() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    app.feed(&[KeyChord::ctrl(Key::Char('c'))]);
    assert!(!app.quit_requested());
    assert_eq!(writes(&app), vec![vec![0x03]]);
}

// -- getting out -----------------------------------------------------------

#[test]
fn ctrl_q_is_the_childs_now_and_does_not_unlock() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    assert!(app.model.pane_locked);
    app.feed(&[wf_tui::input::KeyChord::ctrl(Key::Char('q'))]);
    assert!(app.model.pane_locked, "Ctrl+Q no longer leaves the pane");
    assert_eq!(writes(&app), vec![vec![0x11]], "it went to the child");
}

#[test]
fn the_hatch_unlocks_and_is_never_sent_to_the_shell() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    app.feed(&[HATCH]);
    assert!(!app.model.pane_locked);
    assert!(
        writes(&app).is_empty(),
        "Alt+Left is ours, never the child's"
    );

    app.feed(&[Key::Down]);
    assert_eq!(
        app.selected_label(),
        "rollup ranks",
        "the tree answers again"
    );
}

#[test]
fn the_footer_says_who_has_the_keyboard() {
    let mut app = with_pane();
    on_a_session(&mut app);
    let footer = app.screen().last().unwrap().clone();
    assert!(
        footer.contains("right type"),
        "offered on a session:\n{footer}"
    );
    assert!(!footer.contains("INPUT"));

    app.feed(&[Key::Right]);
    let footer = app.screen().last().unwrap().clone();
    assert!(footer.contains("INPUT"), "{footer}");
    assert!(footer.contains("alt+left back to tree"), "{footer}");
    assert!(
        !footer.contains("quit"),
        "no hint for a key the pane owns:\n{footer}"
    );

    app.feed(&[HATCH]);
    let footer = app.screen().last().unwrap().clone();
    assert!(!footer.contains("INPUT"), "{footer}");
}

#[test]
fn the_footer_does_not_offer_to_type_on_a_folder() {
    let app = with_pane();
    let footer = app.screen().last().unwrap().clone();
    assert!(!footer.contains("right type"), "{footer}");
}

// -- paste -----------------------------------------------------------------

#[test]
fn a_paste_is_one_write_with_returns_for_newlines() {
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    app.send(Msg::Paste("one\ntwo\nthree".into()));
    assert_eq!(writes(&app), vec![b"one\rtwo\rthree".to_vec()]);
}

#[test]
fn a_paste_is_marked_for_a_child_that_asked() {
    // Claude Code sets mode 2004. With the markers it takes the lines as one
    // prompt; without them it would submit after the first.
    let mut app = with_pane();
    on_a_session(&mut app);
    app.feed(&[Key::Right]);
    app.output("\x1b[?2004h");
    app.send(Msg::Paste("one\ntwo".into()));
    assert_eq!(writes(&app).last().unwrap(), b"\x1b[200~one\rtwo\x1b[201~");
}

#[test]
fn a_paste_into_the_tree_goes_nowhere() {
    // Replayed as keys it would hit bindings: "vz\n" would fold, unfold and
    // lock, and an Esc in the clipboard would quit.
    let mut app = with_pane();
    let before = app.model.tree.rows().len();
    app.send(Msg::Paste("v\u{1b}z\n".into()));
    app.draw();
    assert!(writes(&app).is_empty());
    assert!(!app.quit_requested());
    assert_eq!(app.model.tree.rows().len(), before);
}
