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
use crate::diary::far::FarProject;
use crate::diary::merge::{self, Part};
use crate::diary::{idle, tally, Fact, Kind, Who};

/// How long nobody may touch the keyboard or mouse before a "working in
/// another app" mark is taken off: the same quarter of an hour a top-priority
/// project is given, since that is what the mark is for.
pub const LEFT: Duration = Duration::from_secs(15 * 60);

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
    /// Each box's copy is kept beside it, under `time/hosts` (M3.28).
    pub fn keep_time(&self) {
        let dir = wf_core::dirs::instance_dir().join("time");
        self.diary.keep_in(&dir);
        self.boxes
            .keep_in(&dir.join("hosts"), &wf_core::links::file());
    }

    /// Keep it somewhere else, links file and all. For a test that is about
    /// the record.
    pub fn keep_time_in(&self, dir: &std::path::Path) {
        self.diary.keep_in(dir);
        self.boxes
            .keep_in(&dir.join("hosts"), &dir.join("links.json"));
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
        self.who_of_project(entities, project, branch)
    }

    /// The same, for the project itself: on `branch` when a checkout says so,
    /// and otherwise on whatever its own folder is on.
    pub(crate) fn who_of_project(
        &self,
        entities: &[Entity],
        project: EntityId,
        branch: Option<String>,
    ) -> Option<Who> {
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
                agent: p.agent.clone(),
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

    /// Somebody said they are working on a project in another app, or
    /// stopped. `at` is when, which for a mark the daemon takes off by itself
    /// is the moment the machine went quiet rather than the moment that was
    /// noticed.
    pub(crate) fn note_away(&self, who: Who, on: bool, at: u64) {
        let kind = if on { Kind::Away } else { Kind::Back };
        self.diary.write(Fact::new(at, kind, 0, Some(who)));
        if self.diary.is_kept() {
            self.announce(Event::Today(self.today()));
        }
    }

    /// A session's row went. Whatever it was doing is over.
    pub(crate) fn note_gone(&self, session: EntityId) {
        if self.diary.is_kept() {
            let fact = Fact::new(clock::now_ms(), Kind::Off, session.0, None);
            self.diary.write(fact);
        }
    }

    /// The pane landed on a session. Whether that was looking at it or going
    /// past it is the arithmetic's to say, from when it [`Daemon::left`].
    pub fn looked(&self, session: EntityId) {
        if !self.diary.is_kept() {
            return;
        }
        if let Some(who) = self.with_world(|rows| self.who_of(rows, session)) {
            let fact = Fact::new(clock::now_ms(), Kind::Looked, session.0, Some(who));
            self.diary.write(fact);
        }
    }

    /// The pane moved off a session, or the client showing it went.
    pub fn left(&self, session: EntityId) {
        if self.diary.is_kept() {
            let fact = Fact::new(clock::now_ms(), Kind::Left, session.0, None);
            self.diary.write(fact);
        }
    }

    /// Somebody typed into a session.
    pub fn typed(&self, session: EntityId) {
        if !self.diary.is_kept() {
            return;
        }
        if let Some(who) = self.with_world(|rows| self.who_of(rows, session)) {
            self.diary.typed(session.0, who);
        }
    }

    /// What the record says about `from` to `to`, in seconds since the epoch:
    /// this machine's, and every box's copy, as one (M3.28). Where a session
    /// ran makes no difference to how its time is counted; a project with a
    /// copy here and one on a box is one project.
    pub fn time_report(&self, from: u64, to: u64) -> TimeReport {
        let mut report = self.diary.report(from, to);
        if !self.boxes.any() {
            return report;
        }
        let here: Vec<FarProject> = self.with_world(|rows| {
            rows.iter()
                .filter_map(|e| match e {
                    Entity::Project(p) => Some(FarProject {
                        name: p.name.clone(),
                        path: p.path.clone(),
                        agent: p.agent.clone(),
                        home: p.home.clone(),
                    }),
                    _ => None,
                })
                .collect()
        });
        let mut parts = vec![Part {
            machine: String::new(),
            projects: here,
            spans: std::mem::take(&mut report.spans),
        }];
        for (machine, projects, spans) in self.boxes.spans(from, to) {
            parts.push(Part {
                machine,
                projects,
                spans,
            });
        }
        report.spans = merge::together(parts, &self.boxes.links());
        report
    }

    /// Today so far, from local midnight, everywhere.
    pub fn today(&self) -> TimeReport {
        let now = clock::now();
        self.time_report(clock::midnight(now), now + 1)
    }

    /// A box said something new: everyone's today changes with it.
    pub fn boxes_moved(&self) {
        if self.diary.is_kept() {
            self.announce(Event::Today(self.today()));
        }
    }

    /// The minute came round: a heartbeat if anything is live, and today's
    /// totals to everyone, which is also every client's clock.
    pub fn minute(&self) {
        let now = clock::now_ms();
        let before = self.diary.tick();
        // A minute that took much longer than a minute is a machine that
        // slept, and nobody was working in another app through that.
        if now.saturating_sub(before) > tally::RULES.gap {
            self.forget_elsewhere(before);
        } else if let Some(idle) = idle::idle().filter(|idle| *idle >= LEFT) {
            // Nor through a quarter of an hour of nobody at the keyboard:
            // ended at the last touch, not at the moment it was noticed.
            self.forget_elsewhere(now.saturating_sub(idle.as_millis() as u64));
        }
        if self.diary.is_kept() {
            self.announce(Event::Today(self.today()));
        }
    }

    /// Take every "working in another app" mark off, as of `at`.
    fn forget_elsewhere(&self, at: u64) {
        let marked: Vec<EntityId> = self.with_world(|rows| {
            rows.iter()
                .filter_map(|e| match e {
                    Entity::Project(p) if p.elsewhere != 0 => Some(p.id),
                    _ => None,
                })
                .collect()
        });
        for project in marked {
            self.set_elsewhere(project, false, at);
        }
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
                archived: false,
                priority: true,
                muted: false,
                elsewhere: 0,
                agent: String::new(),
                home: String::new(),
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
                muted: false,
            })
        });
        daemon.set_status(session, status::RUNNING);
        daemon.set_status(session, status::FINISHED_UNREAD);
        // Being read is not the session stopping again: the pane going past a
        // finished row must not start a second grace.
        daemon.set_status(session, status::FINISHED);
        daemon.looked(session);
        daemon.left(session);
        daemon.typed(session);
        daemon.remove(session);

        let facts = daemon.diary.recent();
        let kinds: Vec<Kind> = facts.iter().map(|f| f.k).collect();
        assert_eq!(
            kinds,
            [
                Kind::Start,
                Kind::Busy,
                Kind::Wait,
                Kind::Looked,
                Kind::Left,
                Kind::Typed,
                Kind::Off
            ]
        );
        let who = facts[1].who.clone().expect("who it was about");
        assert_eq!(who.name, "titan-time");
        assert_eq!(who.account, "titan");
        assert_eq!(who.ticket, "TT-671");
        assert!(who.priority);
        assert!(facts.iter().skip(1).all(|f| f.s == session.0));
    }

    #[test]
    fn working_in_another_app_is_counted_until_it_is_taken_off() {
        let dir = std::env::temp_dir().join(format!("wf-elsewhere-{}", std::process::id()));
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
                archived: false,
                priority: false,
                muted: false,
                elsewhere: 0,
                agent: String::new(),
                home: String::new(),
            })
        });
        daemon.note_branch(project, "TT-700-studio");
        let at = clock::now_ms() - 20 * 60_000;
        assert!(daemon.set_elsewhere(project, true, at));
        let since = daemon.with_world(|rows| {
            rows.iter().find_map(|e| match e {
                Entity::Project(p) if p.id == project => Some(p.elsewhere),
                _ => None,
            })
        });
        assert_eq!(since, Some(at / 1000), "the row says since when");
        assert!(daemon.set_elsewhere(project, false, at + 10 * 60_000));
        assert!(
            !daemon.set_elsewhere(EntityId(999), true, at),
            "no such project"
        );

        let facts = daemon.diary.recent();
        let away: Vec<(Kind, String)> = facts
            .iter()
            .filter(|f| matches!(f.k, Kind::Away | Kind::Back))
            .map(|f| (f.k, f.who.clone().unwrap_or_default().ticket))
            .collect();
        assert_eq!(
            away,
            [(Kind::Away, "TT-700".into()), (Kind::Back, "TT-700".into())]
        );
    }

    #[test]
    fn a_linked_project_s_time_on_a_box_is_counted_here_once() {
        use crate::diary::far::{FarProject, Header};
        let dir = std::env::temp_dir().join(format!("wf-everywhere-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let daemon = Daemon::new();
        daemon.keep_time_in(&dir);
        let path = "C:/Mendix/WebCoQuote";
        let project = daemon.insert_entity(|id| {
            Entity::Project(Project {
                id,
                name: "WebCoQuote".into(),
                path: path.into(),
                isolated: false,
                account: "titan".into(),
                pinned: false,
                later: false,
                archived: false,
                priority: false,
                muted: false,
                elsewhere: 0,
                agent: String::new(),
                home: String::new(),
            })
        });
        let now = clock::now_ms();
        let at = now - 30 * 60_000;
        assert!(daemon.set_elsewhere(project, true, at));
        assert!(daemon.set_elsewhere(project, false, at + 10 * 60_000));
        // This daemon was watching through it.
        for minute in 1..10 {
            let beat = Fact::new(at + minute * 60_000, Kind::Beat, 0, None);
            daemon.diary.write(beat);
        }
        // The box's copy is somewhere else on disk, and linked by hand.
        let there = "D:/apps/WebCoQuote";
        std::fs::write(
            dir.join("links.json"),
            format!(
                r#"{{"joined":[[{{"machine":"","path":"{path}"}},{{"machine":"studio-box","path":"{there}"}}]]}}"#
            ),
        )
        .unwrap();
        let who = Who {
            path: there.into(),
            name: "WebCoQuote".into(),
            account: "titan".into(),
            ..Who::default()
        };
        let header = Header {
            projects: vec![FarProject {
                name: "WebCoQuote".into(),
                path: there.into(),
                ..FarProject::default()
            }],
        };
        let mut facts = vec![
            Fact::new(at + 5 * 60_000, Kind::Busy, 9, Some(who.clone())),
            Fact::new(at + 15 * 60_000, Kind::Off, 9, Some(who)),
        ];
        let mut t = at + 5 * 60_000;
        while t < at + 15 * 60_000 {
            facts.push(Fact::new(t, Kind::Beat, 0, None));
            t += 60_000;
        }
        facts.sort_by_key(|f| f.t);
        assert_eq!(daemon.boxes.take("studio-box", header, facts), 12);

        let report = daemon.time_report(at / 1000 - 60, now / 1000 + 60);
        let seen: Vec<(u64, &str, bool)> = report
            .spans
            .iter()
            .map(|s| (s.end - s.start, s.path.as_str(), s.away))
            .collect();
        // Ten minutes in another app here, then the box's session's five that
        // came after: the five that overlapped are the other app's.
        assert_eq!(seen, [(600, path, true), (300, path, false)]);
        assert_eq!(daemon.today().spans.len(), 2, "today's line says it too");
    }

    #[test]
    fn a_daemon_that_keeps_no_record_says_nothing() {
        let daemon = Daemon::new();
        daemon.minute();
        assert!(daemon.time_report(0, u64::MAX / 2000).spans.is_empty());
    }
}
