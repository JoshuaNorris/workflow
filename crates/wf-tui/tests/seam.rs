//! The Layer 4 seam, driven from outside the crate.
//!
//! This is the only thing that can tell us the boundary holds while only one
//! side of it is real. `Fleet` is a harness whose vocabulary is its own, and
//! every assertion here is that the app followed it — the dot, the rollup
//! order, the footer's wording, the badges, the pane's notice, the help legend
//! and the jump list — **without a single file under `src/view/` knowing it
//! exists.**
//!
//! Two shapes of failure, and it takes both to catch them:
//!
//! * **Layer 3 keeping a table of its own.** Every Fleet id is unknown to
//!   Claude Code, so a `view/` that read a local table would draw nothing.
//! * **Layer 3 special-casing an id it recognises.** Ids alone would not catch
//!   that, because no Fleet session carries one — so Fleet deliberately
//!   *reuses* `running`, with its own label, glyph and rank. An
//!   `if status == RUNNING` anywhere in `view/` goes red on that one.

mod harness;

use harness::App;

use wf_core::proto::EntityId;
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
/// The same spelling Claude Code uses, on purpose, meaning something else.
const RUNNING: &str = "running";
/// And one Claude Code id Fleet does *not* declare, so the offline path has
/// something to fall through.
const CLAUDE_CODE_DISCONNECTED: &str = "disconnected";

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
    // Claude Code's id, Fleet's meaning: to Fleet a running fleet is the
    // *calmest* thing there is, and it says so with its own word and its own
    // rank. Anything in Layer 3 that thinks it knows what `running` means
    // disagrees with this row.
    StatusKind {
        id: RUNNING,
        label: "all quiet",
        rank: 2,
        role: Role::Muted,
        glyph: Glyph {
            unicode: '◇',
            ascii: 'Q',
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

/// One project, one session of each Fleet status.
fn fleet_app() -> App {
    fleet_app_sized(90, 24)
}

fn fleet_app_sized(width: u16, height: u16) -> App {
    let mut b = TreeBuilder::new().harness(HARNESS);
    let base = b.project("orbit");
    b.session(base, "telemetry", THINKING);
    b.session(base, "ingest", BLOCKED);
    b.session(base, "archive", PARKED);
    b.session(base, "relay", RUNNING);
    App::with_model(
        Model::new(b.build(), Theme::DARK, Caps::ASCII),
        width,
        height,
    )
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
fn the_pane_shows_the_harnesss_notice_for_the_session_it_is_showing() {
    let mut app = fleet_app();
    // The pane is attached to `ingest`, which is blocked.
    let ingest = app.model.tree.rows()[2].id;
    let key = app.model.tree.node(ingest).key;
    app.model.pane = Some(harness::pane_on(EntityId(key), "ingest"));
    app.draw();
    assert!(
        app.shows("fleet wants an answer"),
        "the pane border should carry Fleet's notice:\n{}",
        app.dump()
    );

    // And keeps it while the cursor walks away. The notice describes what the
    // pane is showing, not what the cursor is on — which is the whole reason
    // it stopped reading the selected row.
    app.feed(&[Key::Down, Key::Down, Key::Down, Key::Down]);
    assert_eq!(app.selected_label(), "relay");
    assert!(
        app.shows("fleet wants an answer"),
        "the notice follows the pane, not the cursor:\n{}",
        app.dump()
    );
}

#[test]
fn help_lists_the_harnesss_status_vocabulary() {
    // Tall enough for the whole legend without scrolling, which is a fact
    // about this test rather than about help.
    let mut app = fleet_app_sized(90, 40);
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
fn an_id_claude_code_also_uses_is_still_the_harnesss_to_define() {
    // The assertion that catches a special case rather than a table. Fleet
    // spells one status the way Claude Code does and means something else by
    // it; every one of these would be wrong if any Layer 3 file had an opinion
    // about `running`.
    let kind = HARNESS.status(RUNNING);
    assert_eq!(kind.label, "all quiet");
    assert_eq!(kind.glyph.ascii, 'Q');
    assert_eq!(kind.rank, 2, "calmer than thinking, in Fleet's order");

    let app = fleet_app();
    let line = app.line_containing("relay");
    assert!(line.contains('Q'), "Fleet's glyph, not a dot: {line:?}");
    assert!(
        !line.contains('>'),
        "and not Claude Code's running glyph: {line:?}"
    );

    // And it does not win the rollup, although Claude Code ranks it fourth.
    assert_eq!(app.model.tree.rows()[0].status, Some(BLOCKED));
}

#[test]
fn going_offline_uses_the_harnesss_own_word_for_it() {
    // Layer 3 decides that a session behind a dead daemon is disconnected; the
    // harness decides what that is called. Fleet does not declare the id, so
    // this is the fallback path — and it must not silently become "parked".
    let mut app = fleet_app();
    app.send(wf_tui::Msg::Link(wf_tui::msg::LinkEvent::Down(
        "no daemon".into(),
    )));
    app.draw();
    assert_eq!(
        HARNESS.disconnected().id,
        HARNESS.unknown().id,
        "Fleet has no word for it, so it falls through to its idlest — which          is the behaviour to change if that ever reads wrong"
    );
    assert_ne!(
        CLAUDE_CODE_DISCONNECTED,
        HARNESS.disconnected().id,
        "and never Claude Code's"
    );
}

#[test]
fn an_unknown_status_falls_back_to_the_harnesss_idlest_one() {
    // Not Claude Code's "fresh": Fleet's lowest-ranked entry.
    assert_eq!(HARNESS.unknown().id, PARKED);
    assert_eq!(HARNESS.status("no such status").id, PARKED);
}
