//! Pointing the app at a folder, taking one off the list, and stopping the
//! background process — driven through the app, as a person would.
//!
//! The wording is under test here as much as the requests are, because the app
//! now has two verbs a hurried person could confuse: one takes a row off a
//! list, the other deletes a checkout. If the panel in front of them stops
//! saying which, these go red.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session, TimeReport, Worktree};
use wf_tui::input::keymap::Binding;
use wf_tui::model::tree::Tree;
use wf_tui::msg::LinkEvent;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Action, Effect, Key, KeyChord, Keymap, Model, Msg};

const PROJECT: EntityId = EntityId(1);
const WORKTREE: EntityId = EntityId(2);
const SESSION: EntityId = EntityId(3);

fn world() -> Vec<Entity> {
    vec![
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
        Entity::Worktree(Worktree {
            id: WORKTREE,
            project: PROJECT,
            name: "feat/x".into(),
            path: "C:/code/workflow-worktrees/feat-x".into(),
            ours: true,
        }),
        Entity::Session(Session {
            id: SESSION,
            parent: WORKTREE,
            name: "fix the tree".into(),
            status: "running".into(),
            permission_mode: None,
            model: None,
            waiting: false,
            muted: false,
            updated: 0,
        }),
    ]
}

fn app() -> App {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 24);
    app.send(Msg::Daemon(Event::Snapshot { entities: world() }));
    app.draw();
    app
}

fn type_in(app: &mut App, text: &str) {
    let keys: Vec<Key> = text.chars().map(Key::Char).collect();
    app.feed(&keys);
}

/// What an overlay says, as one line with the panel's borders and wrapping
/// taken out — a sentence that reads correctly should not have to be asserted
/// in the widths it happened to break at.
fn said(app: &App) -> String {
    app.overlay_lines()
        .join(" ")
        .replace('|', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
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

/// Open the jump list and choose the first row matching `query`.
fn choose(app: &mut App, query: &str) {
    app.feed(&[Key::Char('/')]);
    type_in(app, query);
    app.feed(&[Key::Enter]);
}

#[test]
fn a_folder_is_typed_in_and_the_daemon_is_asked_to_register_it() {
    let mut app = app();
    app.feed(&[Key::Char('a')]);
    assert!(app.overlay_shows("folder"), "{}", app.dump());

    // Absolute where the test runs: a drive path is relative on Linux, and
    // gets the working directory put in front of it.
    let other = if cfg!(windows) {
        "C:/code/other"
    } else {
        "/code/other"
    };
    type_in(&mut app, other);
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::AddProject {
            path: other.into(),
            agent: String::new()
        }),
        "{:?}",
        requests(&app)
    );
}

/// **A folder can be added as one of its agents' project**: the second field
/// names the agent, and the daemon is asked for that project rather than the
/// folder's ordinary one.
#[test]
fn an_agent_typed_under_the_folder_asks_for_that_agents_project() {
    let mut app = app();
    app.feed(&[Key::Char('a')]);
    assert!(app.overlay_shows("agent"), "{}", app.dump());
    let other = if cfg!(windows) {
        "C:/code/pennyworth"
    } else {
        "/code/pennyworth"
    };
    type_in(&mut app, other);
    app.feed(&[Key::Tab]);
    type_in(&mut app, " hanz ");
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::AddProject {
            path: other.into(),
            agent: "hanz".into()
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_path_pasted_with_quotes_round_it_is_still_that_path() {
    // What copying a folder in Windows Explorer actually gives you.
    let mut app = app();
    app.feed(&[Key::Char('a')]);
    let other = if cfg!(windows) {
        "C:\\code\\other"
    } else {
        "/code/other"
    };
    app.send(Msg::Paste(format!("\"{other}\"")));
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::AddProject {
            path: other.into(),
            agent: String::new()
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn an_empty_folder_asks_for_nothing() {
    let mut app = app();
    app.feed(&[Key::Char('a'), Key::Enter]);
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
}

#[test]
fn the_project_the_daemon_just_made_is_where_the_cursor_goes() {
    let mut app = app();
    let second = EntityId(9);
    let mut world = world();
    world.push(Entity::Project(Project {
        id: second,
        name: "other".into(),
        path: "C:/code/other".into(),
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
    }));
    app.send(Msg::Daemon(Event::Added { project: second }));
    app.send(Msg::Daemon(Event::Snapshot { entities: world }));
    app.draw();
    assert_eq!(app.selected_label(), "other", "{}", app.dump());
}

#[test]
fn forgetting_a_project_says_that_nothing_on_disk_is_touched() {
    // The sentence that tells this apart from putting a worktree away, which is
    // the row next to it in the same list. A project with a checkout of ours
    // under it is asked a longer question — see below — so this is the one
    // without.
    let mut app = app_with_nothing_of_ours();
    choose(&mut app, "forget");
    assert!(app.overlay_shows("workflow"), "{}", app.dump());
    let said = said(&app);
    assert!(said.contains("Nothing on disk is touched"), "{said}");
    // And there is nothing to tick, because there is nothing the app could
    // remove even if it were asked to.
    assert!(!said.contains("[ ]"), "{said}");

    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: false,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn forgetting_works_from_any_row_in_the_project() {
    let mut app = app();
    // Down twice: the worktree, then the session inside it.
    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "fix the tree", "{}", app.dump());
    choose(&mut app, "forget");
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: false,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn saying_no_to_forgetting_asks_for_nothing() {
    let mut app = app();
    choose(&mut app, "forget");
    app.feed(&[Key::Esc]);
    assert!(
        !requests(&app)
            .iter()
            .any(|r| matches!(r, Request::Forget { .. })),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn stopping_everything_is_confirmed_and_then_leaves() {
    let mut app = app();
    choose(&mut app, "stop everything");
    let said = said(&app);
    assert!(said.contains("Every session it holds ends"), "{said}");
    // And it says what closing the window on its own does instead, because that
    // is the thing people expect to be dangerous and is not.
    assert!(said.contains("leaves them running"), "{said}");

    app.feed(&[Key::Char('y')]);
    assert!(
        app.effects.iter().any(|e| matches!(e, Effect::StopDaemon)),
        "{:?}",
        app.effects
    );
}

#[test]
fn neither_of_the_two_that_end_things_is_on_a_key() {
    // Forgetting a project ends every session in it; stopping the daemon ends
    // every session there is. Neither should be one keystroke away, and the
    // place that is true or false is the map, not a list of letters to try.
    let map = Keymap::default();
    assert!(
        map.chords_for(Action::StopDaemon).is_empty(),
        "{:?}",
        map.chords_for(Action::StopDaemon)
    );
    assert!(
        map.chords_for(Action::Forget).is_empty(),
        "{:?}",
        map.chords_for(Action::Forget)
    );
    // And they are still reachable, or the test above would be satisfied by
    // deleting them.
    let mut app = app();
    choose(&mut app, "stop everything");
    assert!(
        app.overlay_shows("Stop the background process"),
        "{}",
        app.dump()
    );
}

#[test]
fn the_help_screen_lists_the_key_that_adds_a_project() {
    let mut app = app();
    app.feed(&[Key::Char('?')]);
    let line = app.overlay_line("add a project");
    assert!(line.contains("a  add a project"), "{line:?}");
}

#[test]
fn rebinding_the_add_key_changes_what_help_says() {
    // The assertion above would pass on any binding at all, because the label
    // it looks for contains an `a` of its own. This is the one that cannot.
    let mut model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    model.keymap = Keymap::from(vec![
        Binding {
            chord: KeyChord::char('w'),
            action: Action::AddProject,
        },
        Binding {
            chord: KeyChord::char('?'),
            action: Action::Help,
        },
    ]);
    let mut app = App::with_model(model, 90, 30);
    app.feed(&[Key::Char('?')]);
    let line = app.overlay_line("add a project");
    assert!(line.contains("w  add a project"), "{line:?}");
    assert!(!line.contains("a  add a project"), "{line:?}");
}

/// An app showing exactly these entities.
fn app_showing(entities: Vec<Entity>) -> App {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 24);
    app.send(Msg::Daemon(Event::Snapshot { entities }));
    app.draw();
    app
}

/// The same world, with the one checkout marked as none of our business — the
/// shape of a project this app never cut anything under.
fn app_with_nothing_of_ours() -> App {
    let mut entities = world();
    if let Some(Entity::Worktree(w)) = entities.get_mut(1) {
        w.ours = false;
    }
    app_showing(entities)
}

/// Two checkouts this app cut, which is the shape the forget dialog's plural
/// half is written for — and which the single-checkout fixture above means no
/// test ever read.
fn app_with_two_of_ours() -> App {
    let mut entities = world();
    entities.push(Entity::Worktree(Worktree {
        id: EntityId(4),
        project: PROJECT,
        name: "feat/y".into(),
        path: "C:/code/workflow-worktrees/feat-y".into(),
        ours: true,
    }));
    app_showing(entities)
}

#[test]
fn the_dialog_counts_the_checkouts_and_says_it_in_the_plural() {
    let mut app = app_with_two_of_ours();
    choose(&mut app, "forget");
    let said = said(&app);
    assert!(
        said.contains("2 checkouts here were cut by this app"),
        "{said}"
    );
    assert!(said.contains("the checkouts come back as rows"), "{said}");
    assert!(said.contains("[ ] remove them from disk first"), "{said}");
}

#[test]
fn the_plural_dialog_ticks_and_answers_like_the_singular_one() {
    let mut app = app_with_two_of_ours();
    choose(&mut app, "forget");
    app.feed(&[Key::Char(' ')]);
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: true,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_project_with_checkouts_we_cut_is_offered_the_chance_to_put_them_away() {
    // T9's dialog: it says how many, it offers, and it drops the promise the
    // other one makes — which would be a lie the moment anybody ticked this.
    let mut app = app();
    choose(&mut app, "forget");
    let said = said(&app);
    assert!(
        said.contains("1 checkout here was cut by this app"),
        "{said}"
    );
    assert!(said.contains("[ ] remove it from disk first"), "{said}");
    assert!(
        !said.contains("Nothing on disk is touched"),
        "that promise is not this dialog's to make: {said}"
    );
    // Nothing comes back from being forgotten. It comes back if the project is
    // added again, and the sentence has to carry the condition or it is not a
    // true wording either.
    assert!(
        said.contains("add the project again and the checkout comes back as a row"),
        "{said}"
    );
    // And it still says what leaving it alone does, which is the promise it
    // can make.
    assert!(said.contains("Leave the box alone"), "{said}");
}

#[test]
fn leaving_the_box_alone_forgets_and_touches_nothing() {
    let mut app = app();
    choose(&mut app, "forget");
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: false,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn ticking_the_box_asks_for_the_checkouts_to_be_put_away_first() {
    let mut app = app();
    choose(&mut app, "forget");
    app.feed(&[Key::Char(' ')]);
    app.draw();
    assert!(
        app.overlay_shows("[x] remove it from disk"),
        "{}",
        app.dump()
    );

    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: true,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_box_ticked_by_mistake_can_be_unticked() {
    // Space toggles rather than arms: the one destructive answer in this
    // dialog should be as easy to take back as it was to give.
    let mut app = app();
    choose(&mut app, "forget");
    app.feed(&[Key::Char(' '), Key::Char(' ')]);
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: false,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_box_nobody_can_see_cannot_delete_anything() {
    // The one destructive answer in the app, and the only state with no
    // visible indicator: on a panel too short for its last line the box is not
    // drawn, and space and `y` were still a key and still yes. Two keystrokes
    // removed checkouts from disk with nothing on screen having said a box was
    // there at all.
    let mut app = app();
    choose(&mut app, "forget");
    app.resize(90, 6);
    assert!(
        !app.overlay_shows("remove it from disk"),
        "the box did not fit:\n{}",
        app.dump()
    );

    app.feed(&[Key::Char(' ')]);
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: false,
        }),
        "{:?}",
        requests(&app)
    );
    assert!(
        !requests(&app).contains(&Request::Forget {
            project: PROJECT,
            put_away: true,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_panel_too_short_for_the_box_does_not_offer_the_key_for_it() {
    let mut app = app();
    choose(&mut app, "forget");
    assert!(app.overlay_shows("space"), "{}", app.dump());
    app.resize(90, 6);
    assert!(!app.overlay_shows("space"), "{}", app.dump());
}

#[test]
fn the_tail_of_a_long_confirmation_is_on_the_screen() {
    // The panel used to be three lines tall whatever it was asked to say, so
    // the last sentence of the longest dialog in the app — the half about what
    // cannot be got back — was drawn off the bottom of it.
    let mut app = app_with_nothing_of_ours();
    choose(&mut app, "forget");
    let said = said(&app);
    assert!(
        said.contains("no longer as ones this app may remove"),
        "{said}"
    );
}

/// A session in `parent`, in the given state.
fn session_in(id: u64, parent: EntityId, name: &str, status: &str, waiting: bool) -> Entity {
    Entity::Session(Session {
        id: EntityId(id),
        parent,
        name: name.into(),
        status: status.into(),
        permission_mode: None,
        model: None,
        waiting,
        muted: false,
        updated: 0,
    })
}

fn project_named(id: u64, name: &str) -> Entity {
    Entity::Project(Project {
        id: EntityId(id),
        name: name.into(),
        path: format!("C:/code/{name}"),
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

/// Two projects, so there is an order to change: `workflow` (id 1) and
/// `other` (id 4), each with a running conversation so both are above the line.
fn two_projects() -> App {
    let mut entities = world();
    entities.push(project_named(4, "other"));
    entities.push(session_in(5, EntityId(4), "second", "running", false));
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 24);
    app.send(Msg::Daemon(Event::Snapshot { entities }));
    app.draw();
    app
}

fn labels(app: &App) -> Vec<String> {
    app.model
        .tree
        .rows()
        .iter()
        .map(|r| r.label.clone())
        .collect()
}

#[test]
fn m_picks_a_project_up_and_the_arrows_move_it_down_the_list() {
    let mut app = two_projects();
    assert_eq!(
        labels(&app),
        ["workflow", "fix the tree", "other", "second"]
    );

    app.feed(&[Key::Char('m')]);
    assert!(app.shows("moving a project"), "{}", app.dump());
    app.feed(&[Key::Down]);
    // The project carries its conversations with it, and the cursor stays on it.
    assert_eq!(
        labels(&app),
        ["other", "second", "workflow", "fix the tree"]
    );
    assert_eq!(app.selected_label(), "workflow");

    // Past the end it simply stays.
    app.feed(&[Key::Down]);
    assert_eq!(
        labels(&app),
        ["other", "second", "workflow", "fix the tree"]
    );

    // Nothing is sent until it is put down.
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
    app.feed(&[Key::Enter]);
    assert_eq!(
        requests(&app),
        [Request::OrderProjects {
            order: vec![EntityId(4), PROJECT]
        }]
    );
    assert!(!app.shows("moving a project"), "{}", app.dump());
}

#[test]
fn escape_puts_the_list_back_the_way_it_was() {
    let mut app = two_projects();
    app.feed(&[Key::Char('m'), Key::Down, Key::Esc]);
    assert_eq!(
        labels(&app),
        ["workflow", "fix the tree", "other", "second"]
    );
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
    // And Esc was only the end of the move, not a quit.
    assert!(!app.quit_requested());
}

#[test]
fn while_a_project_is_held_other_keys_do_nothing() {
    let mut app = two_projects();
    app.feed(&[Key::Char('m'), Key::Char('a'), Key::Char('v'), Key::Left]);
    assert!(app.model.overlays.is_empty(), "{}", app.dump());
    assert_eq!(
        labels(&app),
        ["workflow", "fix the tree", "other", "second"]
    );
}

#[test]
fn a_move_that_changed_nothing_sends_nothing() {
    let mut app = two_projects();
    app.feed(&[Key::Char('m'), Key::Down, Key::Up, Key::Enter]);
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
}

#[test]
fn the_order_the_daemon_announces_is_the_order_shown() {
    let mut app = two_projects();
    app.send(Msg::Daemon(Event::Ordered {
        projects: vec![EntityId(4), PROJECT],
    }));
    assert_eq!(
        labels(&app),
        ["other", "second", "workflow", "fix the tree"]
    );
}

#[test]
fn with_one_project_there_is_nothing_to_move() {
    let mut app = app();
    app.feed(&[Key::Char('m')]);
    assert!(app.overlay_shows("only one project"), "{}", app.dump());
}

/// Three projects: `busy` running, `parked` with only a waiting session, and
/// `empty` with nothing at all.
fn busy_parked_empty() -> App {
    app_showing(vec![
        project_named(1, "busy"),
        session_in(2, EntityId(1), "working", "running", false),
        project_named(3, "parked"),
        session_in(4, EntityId(3), "later", "finished", true),
        project_named(5, "empty"),
    ])
}

#[test]
fn projects_with_live_sessions_sit_above_the_line_and_the_rest_below() {
    let app = busy_parked_empty();
    assert_eq!(
        labels(&app),
        ["busy", "working", "", "parked", "later", "empty"],
        "{}",
        app.dump()
    );
}

#[test]
fn the_cursor_steps_over_the_line() {
    let mut app = busy_parked_empty();
    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "parked", "{}", app.dump());
    app.feed(&[Key::Up]);
    assert_eq!(app.selected_label(), "working", "{}", app.dump());
}

#[test]
fn with_everything_on_one_side_there_is_no_line() {
    let app = app_showing(vec![project_named(1, "a"), project_named(2, "b")]);
    assert_eq!(labels(&app), ["a", "b"]);
}

#[test]
fn waking_the_last_waiting_session_moves_the_project_above_the_line() {
    let mut app = busy_parked_empty();
    app.send(Msg::Daemon(Event::Upserted(session_in(
        4,
        EntityId(3),
        "later",
        "running",
        false,
    ))));
    assert_eq!(
        labels(&app),
        ["busy", "working", "parked", "later", "", "empty"],
        "{}",
        app.dump()
    );
}

/// `both` has a running session and two waiting ones; `parked` only a waiting
/// one.
fn split_and_parked() -> App {
    app_showing(vec![
        project_named(1, "both"),
        session_in(2, EntityId(1), "going", "running", false),
        session_in(3, EntityId(1), "wait a", "finished", true),
        session_in(4, EntityId(1), "wait b", "finished", true),
        project_named(5, "parked"),
        session_in(6, EntityId(5), "wait c", "finished", true),
    ])
}

#[test]
fn a_project_with_both_kinds_of_session_is_listed_on_both_sides() {
    let app = split_and_parked();
    assert_eq!(
        labels(&app),
        ["both", "going", "", "both", "wait b", "wait a", "parked", "wait c"],
        "{}",
        app.dump()
    );
}

#[test]
fn a_session_marked_waiting_crosses_the_line_and_the_cursor_goes_with_it() {
    let mut app = app_showing(vec![
        project_named(1, "both"),
        session_in(2, EntityId(1), "going", "running", false),
        session_in(3, EntityId(1), "done", "finished", false),
    ]);
    app.feed(&[Key::Down]);
    assert_eq!(app.selected_label(), "done");
    let mark = |on| {
        Msg::Daemon(Event::Upserted(session_in(
            3,
            EntityId(1),
            "done",
            "finished",
            on,
        )))
    };
    app.send(mark(true));
    assert_eq!(labels(&app), ["both", "going", "", "both", "done"]);
    assert_eq!(app.selected_label(), "done");
    app.send(mark(false));
    assert_eq!(labels(&app), ["both", "done", "going"]);
    assert_eq!(app.selected_label(), "done");
}

#[test]
fn each_listing_folds_on_its_own_and_keeps_its_fold() {
    let mut app = split_and_parked();
    // The lower listing: fold it, and the one above stays open.
    app.feed(&[Key::Down, Key::Down, Key::Left]);
    let folded = ["both", "going", "", "both", "parked", "wait c"];
    assert_eq!(labels(&app), folded, "{}", app.dump());
    assert_eq!(app.model.tree.selected_index(), 3);
    // News elsewhere moves neither the cursor nor the folds.
    app.send(Msg::Daemon(Event::Upserted(project_named(7, "new"))));
    app.send(Msg::Daemon(Event::Removed(EntityId(7))));
    assert_eq!(labels(&app), folded);
    assert_eq!(app.model.tree.selected_index(), 3);
    // Nor does the link going and coming back, which lists everything above
    // the line in between.
    app.send(Msg::Link(LinkEvent::Down("gone".into())));
    assert!(!labels(&app).contains(&String::new()), "{}", app.dump());
    app.send(Msg::Link(LinkEvent::Up));
    app.model.rebuild_tree();
    assert_eq!(labels(&app), folded, "{}", app.dump());
}

#[test]
fn a_folded_project_that_only_crosses_the_line_stays_folded() {
    let mut app = split_and_parked();
    app.feed(&[Key::Down; 5]);
    app.feed(&[Key::Left]);
    assert_eq!(app.selected_label(), "parked", "{}", app.dump());
    app.send(Msg::Daemon(Event::Upserted(session_in(
        6,
        EntityId(5),
        "wait c",
        "running",
        false,
    ))));
    assert_eq!(
        labels(&app),
        ["both", "going", "parked", "", "both", "wait b", "wait a"],
        "{}",
        app.dump()
    );
    assert_eq!(app.selected_label(), "parked");
}

#[test]
fn a_project_listed_twice_moves_in_the_group_it_was_picked_up_in() {
    let mut app = split_and_parked();
    // From a waiting session: the lower listing, past `parked`.
    app.feed(&[Key::Down, Key::Down, Key::Down, Key::Char('m'), Key::Down]);
    assert_eq!(
        labels(&app),
        ["both", "going", "", "parked", "wait c", "both", "wait b", "wait a"],
        "{}",
        app.dump()
    );
    assert_eq!(app.model.tree.selected_index(), 5);
}

#[test]
fn the_waiting_half_of_a_later_project_is_under_the_later_line() {
    let mut later = project_named(1, "both");
    if let Entity::Project(p) = &mut later {
        p.later = true;
    }
    let app = app_showing(vec![
        later,
        session_in(2, EntityId(1), "going", "running", false),
        session_in(3, EntityId(1), "wait", "finished", true),
        project_named(4, "empty"),
    ]);
    assert_eq!(
        labels(&app),
        ["both", "going", "", "empty", "later", "both", "wait"],
        "{}",
        app.dump()
    );
}

#[test]
fn an_archived_project_is_listed_once_with_everything_in_it() {
    let mut archived = project_named(1, "old");
    if let Entity::Project(p) = &mut archived {
        p.archived = true;
    }
    let mut app = app_showing(vec![
        archived,
        session_in(2, EntityId(1), "going", "elsewhere", false),
        session_in(3, EntityId(1), "wait", "finished", true),
    ]);
    app.model.tree.expand_all();
    assert_eq!(labels(&app), ["archive", "old", "wait", "going"]);
}

#[test]
fn a_moved_project_stays_on_its_own_side_of_the_line() {
    let mut app = app_showing(vec![
        project_named(1, "busy"),
        session_in(2, EntityId(1), "working", "running", false),
        project_named(3, "empty"),
        project_named(4, "also empty"),
    ]);
    // `empty` swaps with `also empty`, not with `busy` across the line.
    app.feed(&[Key::Down, Key::Down, Key::Char('m'), Key::Down, Key::Enter]);
    assert_eq!(
        labels(&app),
        ["busy", "working", "", "also empty", "empty"],
        "{}",
        app.dump()
    );
}

#[test]
fn t_puts_the_project_away_for_later_and_t_again_brings_it_back() {
    let mut app = app();
    // From a session row: it is the project it is in that moves.
    app.feed(&[Key::Down]);
    app.effects.clear();
    app.feed(&[Key::Char('t')]);
    assert_eq!(
        requests(&app),
        [Request::SetLater {
            project: PROJECT,
            on: true
        }]
    );

    let mut rows = world();
    if let Entity::Project(p) = &mut rows[0] {
        p.later = true;
    }
    app.send(Msg::Daemon(Event::Upserted(rows[0].clone())));
    app.draw();
    // Its session is running, so it stays at the top for now and no line says
    // otherwise.
    assert!(!app.shows("-- later --"), "{}", app.dump());
    // With nothing going and a project still current above it, it is below
    // the named line.
    app.send(Msg::Daemon(Event::Removed(SESSION)));
    app.send(Msg::Daemon(Event::Upserted(Entity::Project(Project {
        id: EntityId(9),
        name: "this week".into(),
        path: "C:/code/this-week".into(),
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
    }))));
    app.draw();
    assert!(app.shows("-- later --"), "{}", app.dump());
    app.effects.clear();
    app.feed(&[Key::Char('t')]);
    assert_eq!(
        requests(&app),
        [Request::SetLater {
            project: PROJECT,
            on: false
        }]
    );
}

#[test]
fn one_marks_the_project_as_top_priority_and_it_stands_out() {
    let mut app = app();
    // From a session row: it is the project it is in that is marked.
    app.feed(&[Key::Down]);
    app.effects.clear();
    app.feed(&[Key::Char('1')]);
    assert_eq!(
        requests(&app),
        [Request::SetPriority {
            project: PROJECT,
            on: true
        }]
    );
    let starred = |app: &App| app.shows("workflow \u{2605}") || app.shows("workflow *");
    app.draw();
    assert!(!starred(&app), "{}", app.dump());

    let mut rows = world();
    if let Entity::Project(p) = &mut rows[0] {
        p.priority = true;
    }
    app.send(Msg::Daemon(Event::Upserted(rows[0].clone())));
    app.draw();
    assert!(starred(&app), "{}", app.dump());
    app.effects.clear();
    app.feed(&[Key::Char('1')]);
    assert_eq!(
        requests(&app),
        [Request::SetPriority {
            project: PROJECT,
            on: false
        }]
    );
}

#[test]
fn e_says_you_are_working_on_it_elsewhere_and_the_row_counts_up() {
    let mut app = app();
    app.feed(&[Key::Down]);
    app.effects.clear();
    app.feed(&[Key::Char('e')]);
    assert_eq!(
        requests(&app),
        [Request::SetElsewhere {
            project: PROJECT,
            on: true
        }]
    );

    let mut rows = world();
    if let Entity::Project(p) = &mut rows[0] {
        p.elsewhere = 1_000_000;
    }
    app.send(Msg::Daemon(Event::Upserted(rows[0].clone())));
    app.send(Msg::Daemon(Event::Today(TimeReport {
        now: 1_000_000 + 42 * 60 + 5,
        ..TimeReport::default()
    })));
    app.draw();
    assert!(app.shows("elsewhere 0:42"), "{}", app.dump());

    app.effects.clear();
    app.feed(&[Key::Char('e')]);
    assert_eq!(
        requests(&app),
        [Request::SetElsewhere {
            project: PROJECT,
            on: false
        }]
    );
}
