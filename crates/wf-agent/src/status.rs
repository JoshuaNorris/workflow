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
//! the `Stop` payload would enumerate them; it does not, it is always empty
//! (see `spikes/subagent-probe`). What it does have is `SubagentStart` and
//! `SubagentStop` as hooks in their own right, each carrying an `agent_id`. So
//! we hold a set of live ids, and a `Stop` arriving while it is non-empty is
//! **held** rather than believed. Nebula spends ~400 lines here because it is
//! reconstructing that set from one side; we are handed both.
//!
//! **The late notice.** Claude sends a permission notification from a *timer*,
//! once a dialog has sat untouched — so one can land after the person already
//! answered and would pin a row red for the rest of the turn. Anything that
//! wants a person is therefore ignored for [`LATE_NOTICE`] after we leave
//! `Waiting`.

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
                self.state = State::Waiting;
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
            HookEvent::SubagentStop { id } => {
                self.subagents.remove(id);
                if self.subagents.is_empty() && self.held.is_some() {
                    self.held = None;
                    self.finish(false);
                }
            }
            HookEvent::Stopped { last_message } => {
                if last_message.is_some() {
                    self.last_message = last_message.clone();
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
        let before = self.status();
        match (busy, self.state) {
            (true, State::Fresh | State::Done) => self.working(now),
            // Held for subagents, so foreground idleness says nothing.
            (false, State::Working) if self.held.is_none() && self.subagents.is_empty() => {
                self.finish(true)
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
        let before = self.status();
        self.read = true;
        before != self.status()
    }

    /// Called on a timer by whoever owns the machine. Releases a `Stop` that
    /// has been held so long that the subagents it waits on are not coming.
    pub fn tick(&mut self, now: Instant) -> bool {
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
        HookEvent::SubagentStop { id: id.into() }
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
    fn progress_says_nothing_while_subagents_are_live() {
        let (mut m, t) = machine();
        m.on(&prompt(), t);
        m.on(&start("a"), t);
        m.on(&stop(), t);
        assert!(!m.progress(false, t));
        assert_eq!(m.status(), status::RUNNING);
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
