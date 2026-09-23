//! The Layer 4 seam, driven from outside the crate.
//!
//! This is the only thing that can tell us the boundary holds while only one
//! side of it is real. `Fleet` is a harness that shares not one status id with
//! Claude Code, and every assertion here is that the app followed it — the dot,
//! the rollup order, the footer's wording, the badges, the pane's notice and the
//! jump list — **without a single file under `src/view/` knowing it exists.**
//!
//! If a future change hardcodes a status, this file goes red.

mod harness;

use harness::App;

use wf_tui::harness::{Badge, Glyph, Harness, HarnessAction, SessionView, StatusKind};
use wf_tui::model::tree::TreeBuilder;
use wf_tui::theme::{Caps, Role, Theme};
use wf_tui::{Effect, Key, Model};

/// A harness from another world: different ids, different labels, different
/// glyphs, and a rank order that is not Claude Code's.
struct Fleet;

const THINKING: &str = "thinking";
const BLOCKED: &str = "blocked";
const PARKED: &str = "parked";

const FLEET_STATUSES: &[StatusKind] = &[
    StatusKind {
        id: BLOCKED,
        label: "blocked on you",
        rank: 9,
        role: Role::Err,
        glyph: Glyph {
            unicode: '■',
            ascii: 'B',
        },
    },
    StatusKind {
        id: THINKING,
        label: "thinking",
        rank: 4,
        role: Role::Accent,
        glyph: Glyph {
            unicode: '▲',
            ascii: 'T',
        },
    },
    StatusKind {
        id: PARKED,
        label: "parked",
        rank: 1,
        role: Role::Dim,
        glyph: Glyph {
            unicode: '□',
            ascii: 'P',
        },
    },
];

const FLEET_ACTIONS: &[HarnessAction] = &[HarnessAction {
    id: "fleet.restart",
    label: "restart the fleet",
}];

impl Harness for Fleet {
    fn statuses(&self) -> &[StatusKind] {
        FLEET_STATUSES
    }

    fn badges(&self, session: &SessionView) -> Vec<Badge> {
        match session.status {
            Some(THINKING) => vec![Badge::new("[hot]", Role::Warn)],
            _ => Vec::new(),
        }
    }

    fn pane_notice(&self, session: &SessionView) -> Option<String> {
        (session.status == Some(BLOCKED)).then(|| "fleet wants an answer".to_string())
    }

    fn actions(&self) -> &[HarnessAction] {
        FLEET_ACTIONS
    }
}

static FLEET: Fleet = Fleet;
const HARNESS: &dyn Harness = &FLEET;

/// One project, three sessions, one of each Fleet status.
fn fleet_app() -> App {
    let mut b = TreeBuilder::new().harness(HARNESS);
    let base = b.project("orbit");
    b.session(base, "telemetry", THINKING);
    b.session(base, "ingest", BLOCKED);
    b.session(base, "archive", PARKED);
    App::with_model(Model::new(b.build(), Theme::DARK, Caps::ASCII), 90, 24)
}

#[test]
fn the_model_takes_the_harness_the_tree_was_built_with() {
    let app = fleet_app();
    assert_eq!(app.model.harness.statuses().len(), FLEET_STATUSES.len());
    assert_eq!(app.model.harness.status(BLOCKED).label, "blocked on you");
}

#[test]
fn the_dot_is_the_harnesss_glyph() {
    let app = fleet_app();
    assert!(
        app.line_containing("telemetry").contains('T'),
        "the row should carry Fleet's thinking glyph:\n{}",
        app.dump()
    );
    assert!(
        app.line_containing("archive").contains('P'),
        "and Fleet's parked one:\n{}",
        app.dump()
    );
}

#[test]
fn rollup_uses_the_harnesss_ranks_not_ours() {
    let app = fleet_app();
    // `blocked` outranks `thinking` in Fleet's table, and no Layer 3 file knows
    // either name. The project's rolled-up dot has to be the blocked one.
    let project = &app.model.tree.rows()[0];
    assert_eq!(project.status, Some(BLOCKED));
    assert!(project.rolled_up);
}

#[test]
fn the_footer_says_what_the_harness_calls_it() {
    let mut app = fleet_app();
    app.feed(&[Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "ingest");
    assert!(
        app.shows("blocked on you"),
        "the footer should use Fleet's label:\n{}",
        app.dump()
    );
}

#[test]
fn a_badge_the_harness_supplies_lands_beside_the_name() {
    let app = fleet_app();
    assert!(
        app.line_containing("telemetry").contains("[hot]"),
        "the thinking session should carry Fleet's badge:\n{}",
        app.dump()
    );
    assert!(
        !app.line_containing("archive").contains("[hot]"),
        "and only that one"
    );
}

#[test]
fn the_pane_shows_the_harnesss_notice() {
    let mut app = fleet_app();
    app.model.pane = Some(harness::pane("ingest"));
    app.feed(&[Key::Down, Key::Down]);
    assert!(
        app.shows("fleet wants an answer"),
        "the pane border should carry Fleet's notice:\n{}",
        app.dump()
    );
}

#[test]
fn help_lists_the_harnesss_status_vocabulary() {
    let mut app = fleet_app();
    app.feed(&[Key::Char('?')]);
    for kind in FLEET_STATUSES {
        assert!(
            app.shows(kind.label),
            "help should list {:?}:\n{}",
            kind.label,
            app.dump()
        );
    }
    assert!(
        !app.shows("needs you"),
        "and nothing from Claude Code's table:\n{}",
        app.dump()
    );
}

#[test]
fn a_named_harness_action_is_reachable_from_the_jump_list() {
    let mut app = fleet_app();
    app.feed(&[Key::Char('/')]);
    app.feed(&[Key::Char('r'), Key::Char('e'), Key::Char('s')]);
    assert!(
        app.shows("restart the fleet"),
        "the jump list should offer Fleet's action:\n{}",
        app.dump()
    );

    app.feed(&[Key::Enter]);
    assert!(
        app.effects
            .iter()
            .any(|e| matches!(e, Effect::Harness(id) if *id == "fleet.restart")),
        "choosing it should hand the id back to the harness"
    );
    assert!(app.model.overlays.is_empty(), "and close the list");
}

#[test]
fn an_unknown_status_falls_back_to_the_harnesss_idlest_one() {
    // Not Claude Code's "fresh": Fleet's lowest-ranked entry.
    assert_eq!(HARNESS.unknown().id, PARKED);
    assert_eq!(HARNESS.status("no such status").id, PARKED);
}
