//! What the agent is doing right now.
//!
//! Pure: events and a clock in, a status out. No I/O, no timers of its own, no
//! `Instant::now()` anywhere in the file — the caller says what time it is, so
//! every rule below is testable to the corner. This is the one part of Layer 4
//! that has to be *right*, because a wrong green dot is exactly the bug the
//! product exists to prevent.
//!
//! ```text
//! Fresh ──prompt──▶ Working ──stop──▶ Done          (+ Failed, Gone)
//!                     ▲  │
//!              tool done  asks
//!                     │  ▼
//!                   Waiting
//! ```
//!
//! **The hard part, and what the spike changed.** `Stop` fires when the
//! *foreground* turn ends, but subagents keep running behind it — a naive
//! `Stop → green` says "done" with five of them still working. The plan hoped
//! the `Stop` payload would enumerate them in `background_tasks`; **on `Stop`
//! that field is empty even when two subagents are demonstrably running**, so
//! the cheap gate does not exist (see `spikes/subagent-probe`).
//!
//! What does exist is better: `SubagentStart` and `SubagentStop` are hooks in
//! their own right, each carrying an `agent_id`, and **`SubagentStop` carries a
//! full `background_tasks` list** — a snapshot of everything still live, taken
//! before the one stopping is removed. So we hold a set of live ids, prefer the
//! agent's own list to our count whenever it sends one, and a `Stop` arriving
//! while the set is non-empty is **held** rather than believed. Nebula spends
//! ~400 lines here because it is reconstructing that set from one side; we are
//! handed both, and a running total we can check ourselves against.
//!
//! **The late notice.** Claude sends a permission notification from a *timer*,
//! once a dialog has sat untouched — so one can land after the person already
//! answered and would pin a row red for the rest of the turn. Anything that
//! wants a person is therefore ignored for [`LATE_NOTICE`] after we leave
//! `Waiting`.
//!
//! **Every rule here rests on a fact about one build of the CLI** — that
//! `Stop` carries no live list, that `SubagentStop` does, that nothing at all
//! fires when a turn is cancelled. [`crate::known`] says which build each was
//! read off and what this machine does wrong if it has changed (T22).

use std::collections::HashSet;
use std::time::{Duration, Instant};

use wf_core::status;

use crate::hooks::HookEvent;

/// How long after leaving `Waiting` a "someone is waiting" notice is treated as
/// stale. It is sent on a timer and can outlive the dialog it describes.
pub const LATE_NOTICE: Duration = Duration::from_secs(5);

/// How long a held `Stop` is held before we stop believing in the subagents it
/// is waiting for. A subagent whose `SubagentStop` never arrives — a crash, a
/// hook dropped on the floor — must not leave a row yellow for ever.
pub const QUIET: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    /// Launched, and not a word from it yet.
    Fresh,
    Working,
    /// Marked as working, and silent for [`SILENCE`]. A cancelled turn, as far
    /// as anything can tell. Behaves as `Working` for every incoming report —
    /// it is the same turn — and differs only in what the row says.
    Quiet,
    /// Stopped, and wants a person.
    Waiting,
    Done,
    /// The turn ended badly: rate limited, overloaded, out of credit. Its own
    /// state because "your agent is stuck" and "your agent wants you" are not
    /// the same news.
    Failed,
    Gone,
}

pub struct Machine {
    state: State,
    /// Live subagents, by the id their `SubagentStart` carried.
    subagents: HashSet<String>,
    /// A `Stop` we did not believe, and when it arrived.
    held: Option<Instant>,
    /// When we last left `Waiting`, for the late-notice guard.
    left_waiting: Option<Instant>,
    /// Whether anyone has looked at this session since it finished.
    read: bool,
    /// The last thing it said, which every `Stop` hands us for free. Layer 3
    /// may show it; parsing the transcript for it is a cut we do not make.
    pub last_message: Option<String>,
    /// Why it failed, in the harness's words.
    pub failure: Option<String>,
}

impl Default for Machine {
    fn default() -> Machine {
        Machine::new()
    }
}

impl Machine {
    pub fn new() -> Machine {
        Machine {
            state: State::Fresh,
            subagents: HashSet::new(),
            held: None,
            left_waiting: None,
            read: false,
            last_message: None,
            failure: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// How many subagents are live. For a badge, and for the tests.
    pub fn subagents(&self) -> usize {
        self.subagents.len()
    }

    /// The status string the session row carries.
    pub fn status(&self) -> &'static str {
        match self.state {
            State::Fresh => status::FRESH,
            State::Working => status::RUNNING,
            State::Quiet => status::STALLED,
            State::Waiting => status::NEEDS_FEEDBACK,
            State::Done if self.read => status::FINISHED,
            State::Done => status::FINISHED_UNREAD,
            State::Failed => status::FAILED,
            State::Gone => status::TERMINATED,
        }
    }

    /// Feed it one report. True when the status string changed — which is
    /// exactly when a client needs telling.
    pub fn on(&mut self, event: &HookEvent, now: Instant) -> bool {
        let before = self.status();
        self.apply(event, now);
        before != self.status()
    }

    fn apply(&mut self, event: &HookEvent, now: Instant) {
        // Nothing revives a session whose process has gone. A late hook from a
        // dying agent must not repaint a dead row.
        if self.state == State::Gone {
            return;
        }
        match event {
            HookEvent::Prompt { .. } => {
                self.held = None;
                self.working(now);
            }
            HookEvent::Tool { .. } | HookEvent::ToolDone => self.working(now),
            HookEvent::Asking => {
                // A notice that outlived the dialog it describes.
                if self
                    .left_waiting
                    .is_some_and(|at| now.duration_since(at) < LATE_NOTICE)
                {
                    return;
                }
                // A turn that has ended is idle, not blocked. Claude sends an
                // idle notice about a minute after a turn finishes, and letting
                // it through would repaint every finished session red a minute
                // later — erasing the one signal this product is built around.
                if self.state == State::Done {
                    return;
                }
                self.state = State::Waiting;
            }
            HookEvent::Answered => {
                // Whatever was waiting has been dealt with, so the row stops
                // saying it wants you (T20). Only from `Waiting`: a refusal or
                // a dismissal is not news about a turn that has already ended,
                // and talking a finished or failed row back into working would
                // be the same mistake the late notice was guarded against, in
                // the other direction.
                if self.state == State::Waiting {
                    self.working(now);
                }
            }
            HookEvent::SubagentStart { id } => {
                // Joins the set, but does **not** clear a held `Stop`: the
                // foreground turn really did end, and it is the last subagent
                // leaving that finishes the session. Clearing it here was a bug
                // — with the stop forgotten, the set emptied and nothing ever
                // said so. What genuinely resumes a turn is a prompt, which is
                // also how a subagent's result comes back.
                self.subagents.insert(id.clone());
                self.working(now);
            }
            HookEvent::SubagentStop { id, live } => {
                self.subagents.remove(id);
                // The agent's own list wins where it gave one. Ours is built
                // from events, and an event that never arrived — a start we
                // missed, a stop dropped — would otherwise hold the row yellow
                // until the quiet timeout. This is the cross-check the spike
                // found: `background_tasks` is useless on `Stop` and complete
                // here.
                if let Some(live) = live {
                    self.subagents = live.iter().cloned().collect();
                }
                if self.subagents.is_empty() && self.held.is_some() {
                    self.held = None;
                    self.finish(false);
                }
            }
            HookEvent::Stopped { last_message } => {
                if last_message.is_some() {
                    self.last_message = last_message.clone();
                }
                // A turn that failed stays failed. If a `Stop` follows a
                // `StopFailure` — nobody has seen the pair live, and the
                // ordering is the CLI's business — believing the second would
                // turn "rate limited" into "finished", which is the wrong half
                // of the truth to keep.
                if self.state == State::Failed {
                    return;
                }
                if self.subagents.is_empty() {
                    self.finish(false);
                } else {
                    // Held. The row stays yellow and says so by staying yellow.
                    self.held = Some(now);
                    self.state = State::Working;
                }
            }
            HookEvent::Failed { why } => {
                self.failure = Some(why.clone());
                self.state = State::Failed;
            }
            HookEvent::Ended => self.state = State::Gone,
        }
    }

    /// The emulator's progress signal (OSC 9;4), which is the **only** word we
    /// get when someone presses Esc to cancel a turn: no hook fires there at
    /// all. Idle while we think it is working means the turn was cancelled.
    ///
    /// Marked read, deliberately: you cancelled it, so you were looking.
    pub fn progress(&mut self, busy: bool, now: Instant) -> bool {
        if self.state == State::Gone {
            return false;
        }
        let before = self.status();
        match (busy, self.state) {
            (true, State::Fresh | State::Done) => self.working(now),
            // **A held `Stop` is the only thing that makes foreground idleness
            // meaningless**, and it is what this used to test for indirectly by
            // asking whether any subagent was live. The difference matters on
            // the one path this signal exists for: cancel a turn with a
            // subagent out and no hook fires at all — no `Stop` to hold, no
            // `SubagentStop` to empty the set — so a set-based guard left the
            // row yellow for ever, which is the exact bug this was written to
            // prevent. The subagents go with the turn that was cancelled.
            (false, State::Working | State::Quiet) if self.held.is_none() => {
                self.subagents.clear();
                self.finish(true);
            }
            _ => {}
        }
        before != self.status()
    }

    /// The process has gone, whatever it was doing.
    pub fn exited(&mut self) -> bool {
        let before = self.status();
        self.state = State::Gone;
        before != self.status()
    }

    /// Someone attached to it, so "finished" is no longer news.
    pub fn seen(&mut self) -> bool {
        if self.state == State::Gone {
            return false;
        }
        let before = self.status();
        self.read = true;
        before != self.status()
    }

    /// Called on a timer by whoever owns the machine. Releases a `Stop` that
    /// has been held so long that the subagents it waits on are not coming.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.state == State::Gone {
            return false;
        }
        let before = self.status();
        if let Some(at) = self.held {
            if now.duration_since(at) >= QUIET {
                self.held = None;
                self.subagents.clear();
                self.finish(false);
            }
        }
        before != self.status()
    }

    /// The session has shown nothing for long enough that it is not working
    /// (T18). **How long that is belongs to the caller**, which is the side
    /// with a clock and a screen; this file only knows what to do about it.
    ///
    /// **Not while a `Stop` is held.** There the foreground turn really has
    /// ended and the row is yellow on behalf of subagents, whose work shows up
    /// nowhere near this session's screen — silence there means nothing, and
    /// calling it quiet would say the session stopped while they were still
    /// going.
    ///
    /// It is the one inference here, and it exists because nothing reports a
    /// cancelled turn: no hook fires on Esc and the CLI sends no progress
    /// sequence (T11), so a row interrupted by hand stayed yellow for ever.
    /// The status it moves to says only that the session went quiet — never
    /// that it finished — and whatever the agent says next puts it back.
    pub fn quiet(&mut self) -> bool {
        if self.state != State::Working || self.held.is_some() {
            return false;
        }
        let before = self.status();
        self.state = State::Quiet;
        before != self.status()
    }

    fn working(&mut self, now: Instant) {
        if self.state == State::Waiting {
            self.left_waiting = Some(now);
        }
        self.state = State::Working;
        self.read = false;
    }

    fn finish(&mut self, read: bool) {
        self.state = State::Done;
        self.read = read;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt() -> HookEvent {
        HookEvent::Prompt {
            text: "do the thing".into(),
        }
    }

    fn stop() -> HookEvent {
        HookEvent::Stopped {
            last_message: Some("done".into()),
        }
    }

    fn start(id: &str) -> HookEvent {
        HookEvent::SubagentStart { id: id.into() }
    }

    fn done(id: &str) -> HookEvent {
        HookEvent::SubagentStop {
            id: id.into(),
            live: None,
        }
    }

    /// A machine and a clock, both at the start.
    fn machine() -> (Machine, Instant) {
        (Machine::new(), Instant::now())
    }

    #[test]
    fn a_fresh_session_is_idle_until_it_is_asked_something() {
        let (m, _) = machine();
        assert_eq!(m.status(), status::FRESH);
    }

    #[test]
    fn a_turn_runs_yellow_and_ends_green() {
        let (mut m, t) = machine();
        assert!(m.on(&prompt(), t));
        assert_eq!(m.status(), status::RUNNING);
        assert!(m.on(&stop(), t));
        assert_eq!(m.status(), status::FINISHED_UNREAD);
        assert_eq!(m.last_message.as_deref(), Some("done"));
    }

    #[test]
    fn looking_at_it_is_what_makes_it_old_news() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&stop(), t);
        assert!(m.seen());
        assert_eq!(m.status(), status::FINISHED);
        // And asking it something again makes it news again.
        m.on(&prompt(), t);
        m.on(&stop(), t);
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn a_stop_with_subagents_still_running_is_not_finished() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        m.on(&start("b"), t);
        assert!(!m.on(&stop(), t), "the row must not change colour");
        assert_eq!(m.status(), status::RUNNING);
        assert_eq!(m.subagents(), 2);

        m.on(&done("a"), t);
        assert_eq!(m.status(), status::RUNNING, "one is still working");
        assert!(m.on(&done("b"), t));
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn a_subagent_starting_after_a_held_stop_keeps_it_working() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        m.on(&stop(), t);
        m.on(&start("b"), t);
        m.on(&done("a"), t);
        assert_eq!(m.status(), status::RUNNING, "b is still out there");
        m.on(&done("b"), t);
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn the_agents_own_list_of_what_is_live_wins_over_our_count() {
        // A `SubagentStart` that never arrived would otherwise hold the row
        // yellow until the quiet timeout half an hour later. `SubagentStop`
        // carries the whole list, so the next one heals it.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        m.on(&stop(), t);
        let stopped_with_another_out = HookEvent::SubagentStop {
            id: "a".into(),
            live: Some(vec!["b".into()]),
        };
        assert!(!m.on(&stopped_with_another_out, t));
        assert_eq!(m.status(), status::RUNNING, "b was never announced to us");
        assert_eq!(m.subagents(), 1);

        let last_one = HookEvent::SubagentStop {
            id: "b".into(),
            live: Some(Vec::new()),
        };
        assert!(m.on(&last_one, t));
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn a_subagent_that_never_reports_back_does_not_hold_the_row_for_ever() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        m.on(&stop(), t);
        assert!(!m.tick(t + QUIET / 2));
        assert_eq!(m.status(), status::RUNNING);
        assert!(m.tick(t + QUIET));
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn a_question_turns_it_red_and_the_answer_turns_it_back() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        assert!(m.on(&HookEvent::Asking, t));
        assert_eq!(m.status(), status::NEEDS_FEEDBACK);
        // Saying yes fires no hook of its own; the gated tool simply runs, and
        // its `PostToolUse` is the first word that the person answered.
        assert!(m.on(&HookEvent::ToolDone, t));
        assert_eq!(m.status(), status::RUNNING);
    }

    #[test]
    fn saying_no_to_a_question_also_turns_the_row_back() {
        // T20. Saying *yes* runs the tool, so `PostToolUse` says so; saying
        // *no* runs nothing, and until `PermissionDenied` was asked for there
        // was no word of it at all — the row stayed red over a question that
        // had been answered, until the agent happened to do something else.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&HookEvent::Asking, t);
        assert_eq!(m.status(), status::NEEDS_FEEDBACK);
        assert!(m.on(&HookEvent::Answered, t));
        assert_eq!(m.status(), status::RUNNING);
    }

    #[test]
    fn an_answer_with_nothing_waiting_on_it_changes_nothing() {
        // The guard that keeps this from being the late notice in reverse: a
        // refusal or a dismissal must not talk a finished or failed turn back
        // into a working one.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&stop(), t);
        assert_eq!(m.status(), status::FINISHED_UNREAD);
        assert!(!m.on(&HookEvent::Answered, t + LATE_NOTICE * 20));
        assert_eq!(m.status(), status::FINISHED_UNREAD);

        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(
            &HookEvent::Failed {
                why: "rate_limit".into(),
            },
            t,
        );
        assert!(!m.on(&HookEvent::Answered, t));
        assert_eq!(m.status(), status::FAILED);
    }

    #[test]
    fn answering_leaves_the_late_notice_guard_armed() {
        // The notice is sent from a timer once a dialog has sat untouched, so
        // one can land just after the answer — including the answer that is a
        // refusal, which is the path T20 added.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&HookEvent::Asking, t);
        m.on(&HookEvent::Answered, t);
        assert!(!m.on(&HookEvent::Asking, t + LATE_NOTICE / 2));
        assert_eq!(m.status(), status::RUNNING);
    }

    #[test]
    fn a_notice_that_outlived_its_dialog_is_ignored() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&HookEvent::Asking, t);
        m.on(&HookEvent::ToolDone, t);
        // The timer-sent notification, arriving after the answer.
        assert!(!m.on(&HookEvent::Asking, t + LATE_NOTICE / 2));
        assert_eq!(m.status(), status::RUNNING);
        // But a real one, later in the same turn, still lands.
        assert!(m.on(&HookEvent::Asking, t + LATE_NOTICE * 2));
        assert_eq!(m.status(), status::NEEDS_FEEDBACK);
    }

    #[test]
    fn cancelling_a_turn_leaves_no_stuck_yellow_dot() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        // Esc: no hook fires at all. The emulator's progress signal is the only
        // word we get, and it says idle.
        assert!(m.progress(false, t));
        assert_eq!(
            m.status(),
            status::FINISHED,
            "you were there; it is not news"
        );
    }

    #[test]
    fn progress_says_nothing_while_a_stop_is_held() {
        // The foreground turn has ended and the subagents have not, so the
        // screen going quiet is exactly what we expect and means nothing.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        m.on(&stop(), t);
        assert!(!m.progress(false, t));
        assert_eq!(m.status(), status::RUNNING);
    }

    #[test]
    fn cancelling_a_turn_with_a_subagent_out_does_not_stick() {
        // Esc with a subagent running fires nothing at all: no `Stop` to hold,
        // no `SubagentStop` to empty the set. Guarding on the set rather than
        // on the held stop left this row yellow for ever.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        assert!(m.progress(false, t));
        assert_eq!(m.status(), status::FINISHED);
        assert_eq!(m.subagents(), 0, "they went with the turn");
    }

    #[test]
    fn a_turn_that_goes_quiet_stops_claiming_to_be_working() {
        // The whole of T18. Nothing reports a cancelled turn — no hook fires on
        // Esc and the CLI sends no progress sequence — so a row interrupted by
        // hand stayed yellow for ever. What is left is the silence.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        assert_eq!(m.status(), status::RUNNING);

        assert!(m.quiet());
        assert_eq!(m.status(), status::STALLED);
        assert!(!m.quiet(), "and it says so once");
    }

    #[test]
    fn a_session_that_was_never_working_cannot_go_quiet() {
        // Silence is only evidence against a claim that it is working. A fresh
        // session, a finished one and one waiting for a person are all quiet
        // by nature.
        for setup in [None, Some(stop()), Some(HookEvent::Asking)] {
            let (mut m, t) = machine();
            if let Some(event) = setup {
                m.on(&prompt(), t);
                m.on(&event, t);
            }
            let before = m.status();
            assert!(!m.quiet(), "{before} should not go quiet");
            assert_eq!(m.status(), before);
        }
    }

    #[test]
    fn a_session_that_went_quiet_and_speaks_again_is_working_again() {
        // A guess, and one that has to be cheap to be wrong about: whatever
        // the agent says next puts the row back where it belongs.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.quiet();
        assert_eq!(m.status(), status::STALLED);

        assert!(m.on(
            &HookEvent::Tool {
                name: "Read".into()
            },
            t
        ));
        assert_eq!(m.status(), status::RUNNING);
    }

    #[test]
    fn a_quiet_session_still_finishes_when_it_says_so() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.quiet();
        assert!(m.on(&stop(), t));
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn going_quiet_is_not_the_same_as_having_been_read() {
        // A turn cancelled by hand is marked read — you pressed Esc, so you
        // were looking. A clock running out is not evidence of anybody.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.quiet();
        m.on(&stop(), t);
        assert_eq!(
            m.status(),
            status::FINISHED_UNREAD,
            "nobody looked at it, so it is still news"
        );
    }

    #[test]
    fn a_held_stop_is_never_called_quiet() {
        // The foreground turn has ended and the row is yellow on behalf of
        // subagents, whose work shows up nowhere near this session's screen.
        // Silence there means nothing, and calling it quiet would say the
        // session stopped while its subagents were still going.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        m.on(&stop(), t);
        assert_eq!(m.status(), status::RUNNING, "held");

        assert!(!m.quiet());
        assert_eq!(m.status(), status::RUNNING);

        // And the hold still releases on its own clock.
        assert!(m.tick(t + QUIET));
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn a_quiet_session_that_asks_for_a_person_gets_one() {
        // After a cancel the agent is sitting at its prompt, and the pane says
        // so in as many words. An idle notice there is the truth, unlike the
        // one that arrives after a turn genuinely finished.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.quiet();
        assert!(m.on(&HookEvent::Asking, t + LATE_NOTICE * 20));
        assert_eq!(m.status(), status::NEEDS_FEEDBACK);
    }

    #[test]
    fn a_finished_session_does_not_go_red_when_it_is_told_it_is_idle() {
        // Claude sends an idle notice about a minute after a turn ends. A turn
        // that has ended is idle, not blocked, and letting this through would
        // erase "done, and nobody has read it" on every session a minute later.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&stop(), t);
        assert!(!m.on(&HookEvent::Asking, t + LATE_NOTICE * 20));
        assert_eq!(m.status(), status::FINISHED_UNREAD);
    }

    #[test]
    fn a_failed_turn_is_not_talked_out_of_it() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(
            &HookEvent::Failed {
                why: "rate_limit".into(),
            },
            t,
        );
        assert!(!m.on(&stop(), t));
        assert_eq!(m.status(), status::FAILED);
    }

    #[test]
    fn a_dead_session_is_not_repainted_by_anything() {
        // Every path that can arrive after the process has gone: a hook still
        // in the queue, a progress byte still in the pipe, someone attaching to
        // read the last screen, and the timer coming round.
        type Poke = dyn Fn(&mut Machine, Instant) -> bool;
        let pokes: [(&str, &Poke); 5] = [
            ("a hook", &|m, t| m.on(&stop(), t)),
            ("progress", &|m, t| m.progress(false, t)),
            ("an attach", &|m, _| m.seen()),
            ("the timer", &|m, t| m.tick(t)),
            ("the silence", &|m, _| m.quiet()),
        ];
        for (what, apply) in pokes {
            let (mut m, t) = machine();
            m.on(&prompt(), t);
            m.on(&start("a"), t);
            m.on(&stop(), t);
            m.exited();
            assert!(!apply(&mut m, t + QUIET * 2), "{what} moved a dead row");
            assert_eq!(m.status(), status::TERMINATED, "after {what}");
        }
    }

    #[test]
    fn a_failed_turn_is_not_a_waiting_one() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        assert!(m.on(
            &HookEvent::Failed {
                why: "rate_limit".into()
            },
            t
        ));
        assert_eq!(m.status(), status::FAILED);
        assert_eq!(m.failure.as_deref(), Some("rate_limit"));
    }

    #[test]
    fn nothing_revives_a_session_that_has_gone() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        assert!(m.on(&HookEvent::Ended, t));
        assert_eq!(m.status(), status::TERMINATED);
        assert!(!m.on(&prompt(), t));
        assert_eq!(m.status(), status::TERMINATED);
    }

    #[test]
    fn the_process_going_ends_it_whatever_it_was_doing() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&HookEvent::Asking, t);
        assert!(m.exited());
        assert_eq!(m.status(), status::TERMINATED);
    }

    #[test]
    fn a_subagent_finishing_arrives_as_a_prompt_nobody_typed() {
        // What the spike found: the notification comes back as
        // `UserPromptSubmit`. The session really is working again, so this is
        // correct rather than merely tolerated.
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&stop(), t);
        let notification = HookEvent::Prompt {
            text: "<task-notification>…".into(),
        };
        assert!(m.on(&notification, t));
        assert_eq!(m.status(), status::RUNNING);
    }
}
