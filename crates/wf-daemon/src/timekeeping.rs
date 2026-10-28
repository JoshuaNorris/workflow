//! What the daemon tells the record of working time, and when (M2.9).
//!
//! [`crate::diary`] is the record and the arithmetic; this is the daemon
//! noticing things and saying so — a session's status moving, somebody
//! typing into one, the minute coming round — and answering questions about
//! it. Every fact is stamped with who it was about *at that moment*, worked
//! out here from the rows, because the rows are the daemon's and the record
//! must not depend on them still being there later.

use std::sync::Arc;
use std::time::Duration;

use wf_core::clock;
use wf_core::proto::{Entity, EntityId, Event, TimeReport};
use wf_core::status;

use crate::daemon::Daemon;
use crate::diary::{tally, Fact, Kind, Who};

/// How often the clock comes round: the heartbeat, and the minute everyone is
/// sent today's totals.
pub const MINUTE: Duration = Duration::from_secs(60);

/// Keep the record's clock going, for as long as the daemon runs.
pub async fn clock(daemon: Arc<Daemon>) {
    let mut tick = tokio::time::interval(MINUTE);
    loop {
        tick.tick().await;
        daemon.minute();
    }
}

impl Daemon {
    /// Start keeping the record of working time in this instance's own
    /// directory. Off until the binary asks: a test's daemon keeps none.
    pub fn keep_time(&self) {
        self.diary
            .keep_in(&wf_core::dirs::instance_dir().join("time"));
    }

    /// Keep it somewhere else. For a test that is about the record.
    pub fn keep_time_in(&self, dir: &std::path::Path) {
        self.diary.keep_in(dir);
    }

    /// Who a session is about, as it stands: its project's name, folder and
    /// account, the branch it is on and the ticket that names, and whether
    /// the project is top priority. `None` for a row that is not a session
    /// under a project.
    pub(crate) fn who_of(&self, entities: &[Entity], session: EntityId) -> Option<Who> {
        let parent = entities.iter().find_map(|e| match e {
            Entity::Session(s) if s.id == session => Some(s.parent),
            _ => None,
        })?;
        let (project, branch) = match entities.iter().find(|e| e.id() == parent)? {
            Entity::Worktree(w) => (w.project, Some(w.name.clone())),
            Entity::Project(p) => (p.id, None),
            Entity::Session(_) => return None,
        };
        let branch = branch.unwrap_or_else(|| {
            self.branches
                .lock()
                .expect("branches lock")
                .get(&project)
                .cloned()
                .unwrap_or_default()
        });
        entities.iter().find_map(|e| match e {
            Entity::Project(p) if p.id == project => Some(Who {
                path: p.path.clone(),
                name: p.name.clone(),
                account: p.account.clone(),
                ticket: tally::ticket(&branch),
                branch: branch.clone(),
                priority: p.priority,
            }),
            _ => None,
        })
    }

    /// The branch a project's own folder is on, as git last said. Only the
    /// record wants it: a session run in the project's folder has no
    /// checkout row to read a branch off.
    pub(crate) fn note_branch(&self, project: EntityId, branch: &str) {
        self.branches
            .lock()
            .expect("branches lock")
            .insert(project, branch.to_string());
    }

    /// A session's status moved. Working, waiting and gone are what the record
    /// cares about; the rest — a fresh row, a saved conversation — are not
    /// anybody's time.
    pub(crate) fn note_status(&self, session: EntityId, now: &str, who: Option<Who>) {
        if !self.diary.is_kept() {
            return;
        }
        let kind = match now {
            status::RUNNING => Kind::Busy,
            status::NEEDS_FEEDBACK
            | status::FINISHED_UNREAD
            | status::FINISHED
            | status::STALLED
            | status::FAILED => Kind::Wait,
            status::TERMINATED => Kind::Off,
            _ => return,
        };
        let mut at = clock::now_ms();
        // A stalled row is only noticed after a minute of silence, and up to a
        // minute after that: the session stopped when its screen last moved.
        if now == status::STALLED {
            if let Some(session) = self.session(session) {
                let quiet = session.silent_for().as_millis() as u64;
                at = at.saturating_sub(quiet);
            }
        }
        self.diary.write(Fact::new(at, kind, session.0, who));
    }

    /// A session's row went. Whatever it was doing is over.
    pub(crate) fn note_gone(&self, session: EntityId) {
        if self.diary.is_kept() {
            let fact = Fact::new(clock::now_ms(), Kind::Off, session.0, None);
            self.diary.write(fact);
        }
    }

    /// Somebody typed into a session, or opened it to look.
    pub fn typed(&self, session: EntityId) {
        if !self.diary.is_kept() {
            return;
        }
        if let Some(who) = self.with_world(|rows| self.who_of(rows, session)) {
            self.diary.typed(session.0, who);
        }
    }

    /// What the record says about `from` to `to`, in seconds since the epoch.
    pub fn time_report(&self, from: u64, to: u64) -> TimeReport {
        self.diary.report(from, to)
    }

    /// The minute came round: a heartbeat if anything is live, and today's
    /// totals to everyone, which is also every client's clock.
    pub fn minute(&self) {
        if !self.diary.is_kept() {
            return;
        }
        self.diary.tick();
        self.announce(Event::Today(self.diary.today()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_core::proto::{Project, Session, Worktree};

    #[test]
    fn a_session_says_what_it_did_and_who_it_was_about() {
        let dir = std::env::temp_dir().join(format!("wf-timekeeping-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let daemon = Daemon::new();
        daemon.keep_time_in(&dir);
        let project = daemon.insert_entity(|id| {
            Entity::Project(Project {
                id,
                name: "titan-time".into(),
                path: "C:/code/titan-time".into(),
                isolated: false,
                account: "titan".into(),
                pinned: false,
                later: false,
                priority: true,
            })
        });
        let checkout = daemon.insert_entity(|id| {
            Entity::Worktree(Worktree {
                id,
                project,
                name: "tt-671-export".into(),
                path: "C:/code/titan-time-tt-671".into(),
                ours: true,
            })
        });
        let session = daemon.insert_entity(|id| {
            Entity::Session(Session {
                id,
                parent: checkout,
                name: "export".into(),
                status: status::FRESH.into(),
                permission_mode: None,
                model: None,
                updated: 0,
                waiting: false,
            })
        });
        daemon.set_status(session, status::RUNNING);
        daemon.set_status(session, status::FINISHED_UNREAD);
        daemon.typed(session);
        daemon.remove(session);

        let facts = daemon.diary.recent();
        let kinds: Vec<Kind> = facts.iter().map(|f| f.k).collect();
        assert_eq!(
            kinds,
            [Kind::Start, Kind::Busy, Kind::Wait, Kind::Typed, Kind::Off]
        );
        let who = facts[1].who.clone().expect("who it was about");
        assert_eq!(who.name, "titan-time");
        assert_eq!(who.account, "titan");
        assert_eq!(who.ticket, "TT-671");
        assert!(who.priority);
        assert!(facts.iter().skip(1).all(|f| f.s == session.0));
    }

    #[test]
    fn a_daemon_that_keeps_no_record_says_nothing() {
        let daemon = Daemon::new();
        daemon.minute();
        assert!(daemon.time_report(0, u64::MAX / 2000).spans.is_empty());
    }
}
