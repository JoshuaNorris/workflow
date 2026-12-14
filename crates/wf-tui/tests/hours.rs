//! Where the time went (M2.9): `c` asks this machine's daemon for today, the
//! answer is a panel of totals and the day as it happened, and the panel steps
//! through days and weeks by asking again. Today's line sits under the list
//! without anybody asking. Driven through the app, as a person would.

mod harness;

use harness::App;

use wf_core::clock::{self, DAY};
use wf_core::proto::{Entity, EntityId, Event, Project, Request, Span, TimeReport};
use wf_tui::model::tree::Tree;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{Effect, Key, Model, Msg};

fn app() -> App {
    let model = Model::new(Tree::new(Vec::new(), Vec::new()), Theme::DARK, Caps::ASCII);
    let mut app = App::with_model(model, 90, 30);
    app.send(Msg::Daemon(Event::Snapshot {
        entities: vec![Entity::Project(Project {
            id: EntityId(1),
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
        })],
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

fn span(project: &str, account: &str, ticket: &str, start: u64, mins: u64) -> Span {
    Span {
        start,
        end: start + mins * 60,
        project: project.into(),
        path: format!("C:/code/{project}"),
        account: account.into(),
        ticket: ticket.into(),
        away: false,
        agent: String::new(),
    }
}

/// A morning: two hours on a titan ticket, overlapping half an hour of
/// personal work.
fn morning(day: u64) -> Vec<Span> {
    let nine = day + 9 * 3600;
    vec![
        span("titan-time", "titan", "TT-671", nine, 120),
        span("workflow", "personal", "", nine + 90 * 60, 60),
    ]
}

#[test]
fn c_asks_for_today_and_the_answer_is_the_panel() {
    let mut app = app();
    let today = clock::midnight(clock::now());
    app.effects.clear();
    app.feed(&[Key::Char('c')]);
    let asked = requests(&app);
    let [Request::Time { from, to }] = asked.as_slice() else {
        panic!("one question, about today: {asked:?}");
    };
    assert_eq!(*from, today);
    assert!(*to > today + DAY - 7200 && *to < today + DAY + 7200);

    app.send(Msg::Daemon(Event::Time(TimeReport {
        from: *from,
        to: *to,
        now: today + 13 * 3600,
        spans: morning(today),
    })));
    app.draw();
    assert!(app.shows("your time"), "{}", app.dump());
    assert!(app.shows("busy 2h30"), "{}", app.dump());
    assert!(app.shows("project time 3h00"), "{}", app.dump());
    assert!(app.shows("TT-671"), "{}", app.dump());
    assert!(app.shows("as it happened"), "{}", app.dump());
    assert!(app.shows("09:00-11:00"), "{}", app.dump());
    assert!(app.shows("titan, titan-time, TT-671"), "{}", app.dump());
}

#[test]
fn the_panel_steps_to_the_day_before_and_to_the_week() {
    let mut app = app();
    app.feed(&[Key::Char('c')]);
    app.send(Msg::Daemon(Event::Time(TimeReport::default())));
    app.draw();
    assert!(app.shows("nothing was counted"), "{}", app.dump());

    let today = clock::midnight(clock::now());
    app.effects.clear();
    app.feed(&[Key::Left]);
    let asked = requests(&app);
    let [Request::Time { from, .. }] = asked.as_slice() else {
        panic!("the day before: {asked:?}");
    };
    assert_eq!(*from, clock::midnight(today - DAY / 2));

    // Its answer replaces the panel, and Tab asks for that day's week.
    app.send(Msg::Daemon(Event::Time(TimeReport::default())));
    app.effects.clear();
    app.feed(&[Key::Tab]);
    let asked = requests(&app);
    let [Request::Time { from, to }] = asked.as_slice() else {
        panic!("a week: {asked:?}");
    };
    assert_eq!(clock::weekday(*from), 1, "from a Monday");
    assert!(*to - *from > 6 * DAY && *to - *from < 8 * DAY);
}

#[test]
fn an_answer_nobody_here_asked_for_puts_nothing_up() {
    let mut app = app();
    app.send(Msg::Daemon(Event::Time(TimeReport::default())));
    app.draw();
    assert!(!app.shows("your time"), "{}", app.dump());
}

#[test]
fn todays_time_sits_under_the_list_without_asking() {
    let mut app = app();
    let today = clock::midnight(clock::now());
    app.send(Msg::Daemon(Event::Today(TimeReport {
        from: today,
        to: today + DAY,
        now: today + 13 * 3600,
        spans: morning(today),
    })));
    app.draw();
    // The sessions panel is narrow here, so the day's total alone.
    assert!(app.shows("+ today 2h30 -"), "{}", app.dump());
    assert!(!app.shows("titan 2h00"), "{}", app.dump());

    // With room, the accounts too.
    app.resize(200, 30);
    assert!(
        app.shows("today 2h30 - titan 2h00 - personal 1h00"),
        "{}",
        app.dump()
    );
}
