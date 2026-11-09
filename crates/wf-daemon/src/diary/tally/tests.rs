//! The arithmetic's tests, kept apart so `tally.rs` stays under the 500-line
//! limit (Rule 3).

use super::*;

const MIN: u64 = 60_000;

fn who(name: &str) -> Who {
    Who {
        path: format!("C:/code/{name}"),
        name: name.into(),
        account: "titan".into(),
        ..Who::default()
    }
}

fn fact(min: u64, k: Kind, s: u64, w: Option<&Who>) -> Fact {
    Fact::new(min * MIN, k, s, w.cloned())
}

/// A heartbeat every minute from `a` to `b`, as the daemon writes them.
fn beats(a: u64, b: u64) -> Vec<Fact> {
    (a..=b).map(|m| fact(m, Kind::Beat, 0, None)).collect()
}

fn minutes(spans: &[Span]) -> Vec<(String, u64, u64)> {
    spans
        .iter()
        .map(|s| (s.project.clone(), s.start / 60, s.end / 60))
        .collect()
}

#[test]
fn working_then_waiting_counts_the_grace_and_no_more() {
    let a = who("app");
    let mut facts = vec![
        fact(0, Kind::Busy, 1, Some(&a)),
        fact(20, Kind::Wait, 1, Some(&a)),
    ];
    facts.extend(beats(1, 26));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(minutes(&spans), [("app".to_string(), 0, 25)]);
}

/// **Two agents in one folder are two projects' time.** The folder alone was
/// the key until agent projects shared one; keyed by it still, Hanz's minutes
/// and Consuela's would be one span under whichever name came last.
#[test]
fn two_agents_in_one_folder_keep_their_own_time() {
    let agent = |name: &str| Who {
        path: "C:/code/pennyworth".into(),
        name: name.into(),
        agent: name.to_lowercase(),
        ..Who::default()
    };
    let (hanz, consuela) = (agent("Hanz"), agent("Consuela"));
    let mut facts = vec![
        fact(0, Kind::Busy, 1, Some(&hanz)),
        fact(0, Kind::Busy, 2, Some(&consuela)),
        fact(10, Kind::Off, 1, Some(&hanz)),
        fact(20, Kind::Off, 2, Some(&consuela)),
    ];
    facts.extend(beats(1, 30));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    let mut got = minutes(&spans);
    got.sort();
    assert_eq!(
        got,
        [("Consuela".to_string(), 0, 20), ("Hanz".to_string(), 0, 10)]
    );
    assert!(spans.iter().all(|s| s.agent == s.project.to_lowercase()));
}

#[test]
fn a_top_priority_project_is_given_fifteen_minutes() {
    let a = Who {
        priority: true,
        ..who("app")
    };
    let mut facts = vec![fact(0, Kind::Wait, 1, Some(&a))];
    facts.extend(beats(1, 20));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(minutes(&spans), [("app".to_string(), 0, 15)]);
}

#[test]
fn typing_keeps_a_session_live_for_the_grace_after() {
    let a = who("app");
    let mut facts = vec![
        fact(0, Kind::Typed, 1, Some(&a)),
        fact(3, Kind::Typed, 1, Some(&a)),
    ];
    facts.extend(beats(1, 10));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(minutes(&spans), [("app".to_string(), 0, 8)]);
}

#[test]
fn two_sessions_in_one_project_count_once_and_two_projects_both_count() {
    let (a, b) = (who("app"), who("site"));
    let mut facts = vec![
        fact(0, Kind::Busy, 1, Some(&a)),
        fact(0, Kind::Busy, 2, Some(&a)),
        fact(0, Kind::Busy, 3, Some(&b)),
        fact(30, Kind::Off, 1, Some(&a)),
        fact(30, Kind::Off, 2, Some(&a)),
        fact(30, Kind::Off, 3, Some(&b)),
    ];
    facts.extend(beats(1, 30));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(
        minutes(&spans),
        [("app".to_string(), 0, 30), ("site".to_string(), 0, 30)]
    );
}

#[test]
fn nothing_is_counted_across_a_sleep() {
    let a = who("app");
    let mut facts = vec![fact(0, Kind::Busy, 1, Some(&a))];
    facts.extend(beats(1, 10));
    // Asleep from minute 10 to 70; the agent was still working before and
    // after, and nobody saw the hour between.
    facts.extend(beats(70, 80));
    facts.push(fact(80, Kind::Off, 1, Some(&a)));
    let spans = tally(&facts, 0, 120 * MIN, 120 * MIN, &RULES);
    assert_eq!(
        minutes(&spans),
        [("app".to_string(), 0, 10), ("app".to_string(), 70, 80)]
    );
}

#[test]
fn a_daemon_starting_again_ends_what_the_last_one_held() {
    let a = who("app");
    let mut facts = vec![fact(0, Kind::Busy, 1, Some(&a))];
    facts.extend(beats(1, 5));
    facts.push(fact(6, Kind::Start, 0, None));
    facts.extend(beats(7, 9));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(minutes(&spans), [("app".to_string(), 0, 6)]);
}

#[test]
fn work_in_another_app_is_its_own_kind_of_span() {
    let a = who("app");
    let mut facts = vec![
        fact(0, Kind::Away, 0, Some(&a)),
        fact(40, Kind::Back, 0, Some(&a)),
    ];
    facts.extend(beats(1, 40));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(minutes(&spans), [("app".to_string(), 0, 40)]);
    assert!(spans[0].away);
}

#[test]
fn time_in_another_app_is_not_also_counted_as_its_sessions_time() {
    let a = who("app");
    let mut facts = vec![
        fact(0, Kind::Busy, 1, Some(&a)),
        fact(10, Kind::Away, 0, Some(&a)),
        fact(25, Kind::Back, 0, Some(&a)),
        fact(40, Kind::Off, 1, Some(&a)),
    ];
    facts.extend(beats(1, 40));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    let got: Vec<(u64, u64, bool)> = spans
        .iter()
        .map(|s| (s.start / 60, s.end / 60, s.away))
        .collect();
    assert_eq!(got, [(0, 10, false), (10, 25, true), (25, 40, false)]);
}

#[test]
fn another_project_running_meanwhile_still_counts() {
    let (a, b) = (who("app"), who("site"));
    let mut facts = vec![
        fact(0, Kind::Away, 0, Some(&a)),
        fact(0, Kind::Busy, 1, Some(&b)),
        fact(30, Kind::Back, 0, Some(&a)),
        fact(30, Kind::Off, 1, Some(&b)),
    ];
    facts.extend(beats(1, 30));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(
        minutes(&spans),
        [("app".to_string(), 0, 30), ("site".to_string(), 0, 30)]
    );
}

#[test]
fn a_span_still_going_ends_now_and_one_from_before_starts_at_from() {
    let a = who("app");
    let mut facts = vec![fact(0, Kind::Busy, 1, Some(&a))];
    facts.extend(beats(1, 50));
    let spans = tally(&facts, 30 * MIN, 120 * MIN, 50 * MIN, &RULES);
    assert_eq!(minutes(&spans), [("app".to_string(), 30, 50)]);
}

#[test]
fn a_ticket_is_read_out_of_the_branch() {
    assert_eq!(ticket("tt-671-export-fix"), "TT-671");
    assert_eq!(ticket("feature/MER-421"), "MER-421");
    assert_eq!(ticket("main"), "");
    assert_eq!(ticket("m3-tree"), "");
    assert_eq!(ticket("v2-1"), "");
    assert_eq!(ticket("fix-12"), "FIX-12");
    assert_eq!(ticket("xtt-1"), "XTT-1");
    assert_eq!(ticket("abtt-"), "");
}

#[test]
fn live_now_ignores_the_heartbeats_it_decides_on() {
    let a = who("app");
    // Working since minute 0, and the machine slept from 5 to now: still
    // working, so the beat that proves it should be written.
    let mut facts = vec![fact(0, Kind::Busy, 1, Some(&a))];
    facts.extend(beats(1, 5));
    assert!(live_at(&facts, 90 * MIN, &RULES));
    facts.push(fact(91, Kind::Wait, 1, Some(&a)));
    assert!(live_at(&facts, 95 * MIN, &RULES));
    assert!(!live_at(&facts, 97 * MIN, &RULES));
}

#[test]
fn going_past_a_session_counts_nothing() {
    let a = who("app");
    let mut facts = vec![
        fact(0, Kind::Looked, 1, Some(&a)),
        Fact::new(2_000, Kind::Left, 1, None),
    ];
    facts.extend(beats(1, 10));
    assert!(tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES).is_empty());
}

#[test]
fn staying_on_a_session_counts_the_grace_from_when_it_began() {
    let a = who("app");
    let mut facts = vec![
        fact(0, Kind::Looked, 1, Some(&a)),
        Fact::new(40_000, Kind::Left, 1, None),
    ];
    facts.extend(beats(1, 10));
    let spans = tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES);
    assert_eq!(minutes(&spans), [("app".to_string(), 0, 5)]);
}

#[test]
fn a_look_still_going_counts_only_once_it_has_lasted() {
    let a = who("app");
    let facts = vec![fact(0, Kind::Looked, 1, Some(&a))];
    assert!(!live_at(&facts, 29_000, &RULES));
    assert!(live_at(&facts, 31_000, &RULES));
    assert!(!live_at(&facts, 6 * MIN, &RULES), "the grace ran out");
}

#[test]
fn a_short_look_ended_by_a_daemon_starting_counts_nothing() {
    let a = who("app");
    let mut facts = vec![
        fact(0, Kind::Looked, 1, Some(&a)),
        Fact::new(5_000, Kind::Start, 0, None),
    ];
    facts.extend(beats(1, 10));
    assert!(tally(&facts, 0, 60 * MIN, 60 * MIN, &RULES).is_empty());
}
