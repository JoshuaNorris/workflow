//! Starting a task, saying something to one, and putting one away — driven
//! through the app, as a person would.
//!
//! The model here is built from a daemon snapshot rather than from the sample
//! tree, because two of these decisions are not about the tree at all: whether
//! a worktree is ours to remove is on the entity, and a request needs the id
//! the daemon knows a row by.

mod harness;

use harness::App;

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session, Worktree};
use wf_tui::model::tree::Tree;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

const PROJECT: EntityId = EntityId(1);
const OURS: EntityId = EntityId(2);
const THEIRS: EntityId = EntityId(3);
const IN_A_WORKTREE: EntityId = EntityId(4);
const IN_THE_PROJECT: EntityId = EntityId(5);
const IN_THEIRS: EntityId = EntityId(6);

/// A project with two worktrees under it — one we cut, one the user did — and a
/// session in each shape: in either checkout, and in the project's own folder.
/// The tree lists all three under the project, with no row for the checkouts.
fn world() -> Vec<Entity> {
    world_with(false)
}

/// The same, for a project that has been set up for a checkout per task or
/// not.
fn world_with(isolated: bool) -> Vec<Entity> {
    vec![
        Entity::Project(Project {
            id: PROJECT,
            name: "workflow".into(),
            path: "C:/code/workflow".into(),
            isolated,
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
            id: OURS,
            project: PROJECT,
            name: "feat/x".into(),
            path: "C:/code/workflow-worktrees/feat-x".into(),
            ours: true,
        }),
        Entity::Worktree(Worktree {
            id: THEIRS,
            project: PROJECT,
            name: "hand-cut".into(),
            path: "C:/code/elsewhere".into(),
            ours: false,
        }),
        Entity::Session(Session {
            id: IN_A_WORKTREE,
            parent: OURS,
            name: "fix the tree".into(),
            status: "running".into(),
            permission_mode: Some("acceptEdits".into()),
            model: None,
            waiting: false,
            muted: false,
            updated: 0,
        }),
        Entity::Session(Session {
            id: IN_THE_PROJECT,
            parent: PROJECT,
            name: "read the plan".into(),
            status: "fresh".into(),
            permission_mode: None,
            model: None,
            waiting: false,
            muted: false,
            updated: 0,
        }),
        Entity::Session(Session {
            id: IN_THEIRS,
            parent: THEIRS,
            name: "tidy the notes".into(),
            status: "fresh".into(),
            permission_mode: None,
            model: None,
            waiting: false,
            muted: false,
            updated: 0,
        }),
    ]
}

fn app() -> App {
    app_with(false)
}

/// A project that has been set up for a checkout per task.
fn isolated_app() -> App {
    app_with(true)
}

fn app_with(isolated: bool) -> App {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 24);
    app.send(Msg::Daemon(Event::Snapshot {
        entities: world_with(isolated),
    }));
    app.draw();
    app
}

/// Put the cursor on the row with this label.
fn go_to(app: &mut App, label: &str) {
    for _ in 0..20 {
        if app.selected_label().contains(label) {
            return;
        }
        app.feed(&[Key::Down]);
    }
    panic!("never reached {label:?}:\n{}", app.dump());
}

/// Type into whatever overlay is up.
fn type_in(app: &mut App, text: &str) {
    let keys: Vec<Key> = text.chars().map(Key::Char).collect();
    app.feed(&keys);
}

/// The requests the app asked the daemon for.
fn requests(app: &App) -> Vec<Request> {
    app.effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send(req) => Some(req.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_new_task_in_a_project_set_up_for_it_cuts_a_branch_and_says_what_to_do() {
    let mut app = isolated_app();
    go_to(&mut app, "workflow");
    app.feed(&[Key::Char('n')]);
    assert!(app.overlay_shows("branch"), "{}", app.dump());

    type_in(&mut app, "feat/y");
    app.feed(&[Key::Tab]);
    type_in(&mut app, "fix the flaky test");
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::Start {
            parent: PROJECT,
            branch: Some("feat/y".into()),
            prompt: "fix the flaky test".into(),
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_project_not_set_up_for_checkouts_is_asked_one_question() {
    // The default for every project: no branch field to answer, and no branch
    // on the wire either.
    let mut app = app();
    go_to(&mut app, "workflow");
    app.feed(&[Key::Char('n')]);
    assert!(!app.overlay_shows("branch"), "{}", app.dump());
    type_in(&mut app, "read the plan");
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::Start {
            parent: PROJECT,
            branch: None,
            prompt: "read the plan".into(),
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn leaving_the_branch_blank_works_in_the_project_itself() {
    // Checkouts are optional even where they are on, and this is where that is
    // true for the person rather than in the daemon: one blank field.
    let mut app = isolated_app();
    go_to(&mut app, "workflow");
    app.feed(&[Key::Char('n'), Key::Tab]);
    type_in(&mut app, "read the plan");
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::Start {
            parent: PROJECT,
            branch: None,
            prompt: "read the plan".into(),
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_new_task_on_a_session_starts_a_sibling_rather_than_refusing() {
    let mut app = app();
    go_to(&mut app, "fix the tree");
    app.feed(&[Key::Char('n')]);
    type_in(&mut app, "and another");
    app.feed(&[Key::Enter]);

    let asked = requests(&app);
    assert!(
        asked.iter().any(|r| matches!(
            r,
            Request::Start { parent, .. } if *parent == PROJECT
        )),
        "started under the project the session is listed in: {asked:?}"
    );
}

#[test]
fn checkouts_per_task_are_turned_on_from_the_jump_list_and_asked_first() {
    let mut app = app();
    go_to(&mut app, "workflow");
    app.feed(&[Key::Char('/')]);
    type_in(&mut app, "checkouts per task");
    app.feed(&[Key::Enter]);
    assert!(app.overlay_shows("checkout of its own"), "{}", app.dump());
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));

    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::SetIsolated {
            project: PROJECT,
            on: true,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_prompt_reaches_the_selected_session_without_the_pane() {
    let mut app = app();
    go_to(&mut app, "fix the tree");
    app.feed(&[Key::Char('p')]);
    type_in(&mut app, "try it again");
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::Prompt {
            session: IN_A_WORKTREE,
            text: "try it again".into(),
        }),
        "{:?}",
        requests(&app)
    );
    assert!(!app.model.pane_locked, "and the pane was never taken");
}

#[test]
fn an_empty_prompt_wakes_nobody() {
    let mut app = app();
    go_to(&mut app, "fix the tree");
    app.feed(&[Key::Char('p'), Key::Enter]);
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
}

#[test]
fn asking_a_project_to_say_something_explains_itself() {
    let mut app = app();
    go_to(&mut app, "workflow");
    app.feed(&[Key::Char('p')]);
    assert!(app.overlay_shows("Select a session"), "{}", app.dump());
    assert!(requests(&app).is_empty());
}

#[test]
fn putting_a_worktree_away_asks_first_and_takes_a_letter() {
    let mut app = app();
    go_to(&mut app, "fix the tree");
    wf_tui::update::harness(&mut app.model, wf_tui::harness::RECLAIM);
    app.draw();
    assert!(app.overlay_shows("Put feat/x away?"), "{}", app.dump());

    // Enter is not yes: the one thing that cannot be undone needs a letter.
    app.feed(&[Key::Enter]);
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));

    wf_tui::update::harness(&mut app.model, wf_tui::harness::RECLAIM);
    app.draw();
    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::Reclaim { worktree: OURS }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_checkout_we_did_not_cut_is_never_ours_to_remove() {
    // The cleanup asymmetry, at the only place a person meets it.
    let mut app = app();
    go_to(&mut app, "tidy the notes");
    wf_tui::update::harness(&mut app.model, wf_tui::harness::RECLAIM);
    app.draw();
    assert!(app.overlay_shows("not made here"), "{}", app.dump());

    app.feed(&[Key::Char('y')]);
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
}

#[test]
fn the_session_this_client_started_is_the_one_it_ends_up_on() {
    let mut app = app();
    go_to(&mut app, "workflow");

    // The daemon says what it made; the row itself arrives separately, and may
    // be either side of it.
    app.send(Msg::Daemon(Event::Started {
        session: EntityId(9),
    }));
    app.send(Msg::Daemon(Event::Upserted(Entity::Session(Session {
        id: EntityId(9),
        parent: OURS,
        name: "the new one".into(),
        status: "fresh".into(),
        permission_mode: None,
        model: None,
        waiting: false,
        muted: false,
        updated: 0,
    }))));
    app.draw();
    assert_eq!(app.selected_label(), "the new one", "{}", app.dump());
}

#[test]
fn a_form_takes_a_pasted_prompt_as_one_line() {
    let mut app = app();
    go_to(&mut app, "fix the tree");
    app.feed(&[Key::Char('p')]);
    app.send(Msg::Paste("two lines\nof prompt".into()));
    app.feed(&[Key::Enter]);

    assert!(
        requests(&app).contains(&Request::Prompt {
            session: IN_A_WORKTREE,
            text: "two lines of prompt".into(),
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn escape_closes_a_form_and_sends_nothing() {
    let mut app = app();
    go_to(&mut app, "fix the tree");
    app.feed(&[Key::Char('p')]);
    type_in(&mut app, "never mind");
    app.feed(&[Key::Esc]);
    assert!(requests(&app).is_empty(), "{:?}", requests(&app));
    assert!(!app.quit_requested(), "and Esc did not leave the app");
}

#[test]
fn a_session_can_be_started_again() {
    let mut app = app();
    go_to(&mut app, "fix the tree");
    wf_tui::update::harness(&mut app.model, wf_tui::harness::START_AGAIN);
    app.draw();
    assert!(app.overlay_shows("Start "), "{}", app.dump());

    app.feed(&[Key::Char('y')]);
    assert!(
        requests(&app).contains(&Request::StartAgain {
            session: IN_A_WORKTREE,
        }),
        "{:?}",
        requests(&app)
    );
}

#[test]
fn a_request_that_could_not_be_carried_out_says_so() {
    // A branch that will not cut, a worktree that will not go, a CLI that is
    // not installed: all of it arrives this way, and a keypress that does
    // nothing and says nothing is the worst answer available.
    let mut app = app();
    app.send(Msg::Daemon(Event::Error {
        message: "claude is not on PATH; install it, or put it there".into(),
    }));
    app.draw();
    assert!(app.overlay_shows("not on PATH"), "{}", app.dump());

    app.feed(&[Key::Esc]);
    assert!(!app.quit_requested(), "and dismissing it is not quitting");
}

/// Every launch is in auto mode now, so that is the badge most rows carry.
#[test]
fn a_session_in_auto_mode_says_so() {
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
                id: IN_THE_PROJECT,
                parent: PROJECT,
                name: "fix the tree".into(),
                status: "running".into(),
                permission_mode: Some("auto".into()),
                model: None,
                waiting: false,
                muted: false,
                updated: 0,
            }),
        ],
    }));
    app.draw();
    assert!(
        app.line_containing("fix the tree").contains("auto"),
        "{}",
        app.dump()
    );
}

/// **A row says what freedoms its session got** (T13).
///
/// `fix the tree` was launched with `acceptEdits`; `read the plan` carries no
/// mode at all, which is what a session launched by something with no such
/// flag looks like. A mode nobody recorded is silence, not a placeholder.
#[test]
fn a_row_says_what_its_session_was_launched_with() {
    let app = app();
    assert!(
        app.line_containing("fix the tree").contains("edits"),
        "the agent's row should say what it may do:\n{}",
        app.dump()
    );
    assert!(
        !app.line_containing("read the plan").contains("edits"),
        "and a session nobody told should say nothing:\n{}",
        app.dump()
    );
}

/// **The badge is the first thing to go when the row runs out of room.**
///
/// The row already carries a rank, a name and a state; the tag is the least of
/// the four, and a name cut short to make space for it is the wrong trade. At
/// this width the name still fits whole and the badge is gone.
///
/// The row is found by a fragment that survives either way, so a regression
/// here reads as the name being cut — which is what it is — rather than as the
/// test harness failing to find a row at all.
#[test]
fn a_narrow_row_keeps_the_name_and_drops_the_badge() {
    // 24 columns, down from 56: the row used to sit two levels deep, under a
    // checkout, and a session is one level shallower now, so it takes a
    // narrower screen to run it out of room.
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 24, 24);
    app.send(Msg::Daemon(Event::Snapshot { entities: world() }));
    app.draw();
    let row = app.line_containing("fix the");
    assert!(
        row.contains("fix the tree"),
        "the name should survive whole; the badge is what gives way:\n{}",
        app.dump()
    );
    assert!(
        !row.contains("edits"),
        "and the badge should be gone:\n{}",
        app.dump()
    );
}

/// **A mode nobody has a short word for is cut, not dropped.**
///
/// The `other` arm of the harness's table shows an unfamiliar mode as the CLI
/// spells it, and those are long. Uncapped, such a badge costs so much room
/// that it loses the fight for space at every width the app is ever drawn at —
/// so the one row worth a second look would be the only row saying nothing.
#[test]
fn an_unfamiliar_mode_is_cut_to_fit_rather_than_dropped() {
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
                id: IN_THE_PROJECT,
                parent: PROJECT,
                name: "fix the tree".into(),
                status: "running".into(),
                permission_mode: Some("someUnheardOfMode".into()),
                model: None,
                waiting: false,
                muted: false,
                updated: 0,
            }),
        ],
    }));
    app.draw();
    let row = app.line_containing("fix the tree");
    assert!(
        row.contains("someUn"),
        "an unfamiliar mode should still say something:\n{}",
        app.dump()
    );
    assert!(
        !row.contains("someUnheardOfMode"),
        "cut to fit, rather than taking the whole row:\n{}",
        app.dump()
    );
}

/// One project, and a session in it on each of the models named.
fn sessions_on(models: &[(&str, Option<&str>)]) -> Vec<Entity> {
    let mut all = vec![Entity::Project(Project {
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
    })];
    for (n, (name, model)) in models.iter().enumerate() {
        all.push(Entity::Session(Session {
            id: EntityId(10 + n as u64),
            parent: PROJECT,
            name: (*name).into(),
            status: "running".into(),
            permission_mode: None,
            model: model.map(str::to_string),
            waiting: false,
            muted: false,
            updated: 0,
        }));
    }
    all
}

/// **Only a session off Opus is tagged with its model.** Every launch asks for
/// Opus, so a tag on every row would say nothing; the one that is different is
/// the one worth seeing.
#[test]
fn a_row_names_its_model_only_when_it_is_not_opus() {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 24);
    app.send(Msg::Daemon(Event::Snapshot {
        entities: sessions_on(&[
            ("fix the tree", Some("claude-opus-5-5")),
            ("just launched", Some("opus")),
            ("tidy the docs", Some("claude-sonnet-5-5")),
        ]),
    }));
    app.draw();
    assert!(
        !app.line_containing("fix the tree").contains("opus"),
        "{}",
        app.dump()
    );
    assert!(
        !app.line_containing("just launched").contains("opus"),
        "{}",
        app.dump()
    );
    assert!(
        app.line_containing("tidy the docs").contains("sonnet"),
        "{}",
        app.dump()
    );
}

/// **The open session's border names its model, version and all.**
#[test]
fn the_pane_border_says_which_model_the_session_is_on() {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII)
        .with_pane(harness::pane_on(EntityId(10), "fix the tree"));
    let mut app = App::with_model(model, 100, 24);
    app.send(Msg::Daemon(Event::Snapshot {
        entities: sessions_on(&[("fix the tree", Some("claude-opus-5-5"))]),
    }));
    app.draw();
    assert!(app.shows(" Opus 5.5 "), "{}", app.dump());
}
