//! The record of working time, added up for a person to read (M2.9).
//!
//! The daemon sends spans — one project, one ticket, one stretch — and this
//! turns them into the three things the app shows: today's line under the
//! sessions panel, the totals by account, project and ticket, and the day as
//! it happened. Pure: spans in, numbers out, so every sum here is tested
//! without a screen.
//!
//! **Two kinds of total, on purpose.** A project is credited every minute it
//! was live, so three projects going at once each count that hour, and the
//! project lines can add up to more than the day. Beside them, *busy* is how
//! long anything at all was going — the union, which never exceeds the clock.
//! Josh decides what to log from both.

use wf_core::clock::{self, DAY};
use wf_core::proto::Span;

/// Which stretch the time panel shows: the day starting at `day` (a local
/// midnight), or the week starting at it (a Monday's).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TimeView {
    pub day: u64,
    pub week: bool,
}

impl TimeView {
    /// Today, the panel's first view.
    pub fn today(now: u64) -> TimeView {
        TimeView {
            day: clock::midnight(now),
            week: false,
        }
    }

    /// What to ask the daemon for, in seconds since the epoch.
    pub fn range(self) -> (u64, u64) {
        if self.week {
            let from = clock::monday(self.day + DAY / 2);
            (from, clock::monday(from + 7 * DAY + DAY / 2))
        } else {
            (self.day, clock::midnight(self.day + DAY + DAY / 2))
        }
    }
}

/// One project's time, and how it splits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectTime {
    pub name: String,
    pub path: String,
    /// Every minute it was live, counted once however many sessions it had.
    pub secs: u64,
    /// Of which, said to be in another app.
    pub away: u64,
    /// By ticket, most first. Time on no ticket is not listed: it is the
    /// project's time less these.
    pub tickets: Vec<(String, u64)>,
}

/// One account's time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountTime {
    /// As the projects name it; empty for the ones nothing names.
    pub account: String,
    /// How long anything in it was live.
    pub busy: u64,
    /// Its projects' time added up, overlaps and all.
    pub summed: u64,
    pub projects: Vec<ProjectTime>,
}

/// Everything, added up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// How long anything at all was live.
    pub busy: u64,
    /// Most busy first.
    pub accounts: Vec<AccountTime>,
}

/// How long a set of stretches covers, counting overlaps once.
pub fn covered(spans: &[&Span]) -> u64 {
    let mut stretches: Vec<(u64, u64)> = spans.iter().map(|s| (s.start, s.end)).collect();
    stretches.sort_unstable();
    let mut total = 0;
    let mut open: Option<(u64, u64)> = None;
    for (a, b) in stretches {
        match open {
            Some((s, e)) if a <= e => open = Some((s, e.max(b))),
            Some((s, e)) => {
                total += e - s;
                open = Some((a, b));
            }
            None => open = Some((a, b)),
        }
    }
    total + open.map_or(0, |(s, e)| e - s)
}

/// The spans added up by account, project and ticket.
pub fn totals(spans: &[Span]) -> Totals {
    let all: Vec<&Span> = spans.iter().collect();
    let mut names: Vec<&str> = spans.iter().map(|s| s.account.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    let mut accounts: Vec<AccountTime> = names
        .into_iter()
        .map(|account| {
            let mine: Vec<&Span> = all
                .iter()
                .copied()
                .filter(|s| s.account == account)
                .collect();
            let projects = projects(&mine);
            AccountTime {
                account: account.to_string(),
                busy: covered(&mine),
                summed: projects.iter().map(|p| p.secs).sum(),
                projects,
            }
        })
        .collect();
    accounts.sort_by(|a, b| b.busy.cmp(&a.busy).then(a.account.cmp(&b.account)));
    Totals {
        busy: covered(&all),
        accounts,
    }
}

fn projects(spans: &[&Span]) -> Vec<ProjectTime> {
    // A project is its folder and the agent it talks to there: several agents
    // can share a folder, and each one's time is its own.
    let mut keys: Vec<(&str, &str)> = spans
        .iter()
        .map(|s| (s.path.as_str(), s.agent.as_str()))
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let mut out: Vec<ProjectTime> = keys
        .into_iter()
        .map(|(path, agent)| {
            let mine: Vec<&Span> = spans
                .iter()
                .copied()
                .filter(|s| s.path == path && s.agent == agent)
                .collect();
            let away: Vec<&Span> = mine.iter().copied().filter(|s| s.away).collect();
            let mut tickets: Vec<&str> = mine
                .iter()
                .map(|s| s.ticket.as_str())
                .filter(|t| !t.is_empty())
                .collect();
            tickets.sort_unstable();
            tickets.dedup();
            let mut tickets: Vec<(String, u64)> = tickets
                .into_iter()
                .map(|t| {
                    let on: Vec<&Span> = mine.iter().copied().filter(|s| s.ticket == t).collect();
                    (t.to_string(), covered(&on))
                })
                .collect();
            tickets.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            ProjectTime {
                // The latest name it had, for a project renamed part way.
                name: mine
                    .iter()
                    .max_by_key(|s| s.end)
                    .map_or_else(String::new, |s| s.project.clone()),
                path: path.to_string(),
                secs: covered(&mine),
                away: covered(&away),
                tickets,
            }
        })
        .collect();
    out.sort_by(|a, b| b.secs.cmp(&a.secs).then(a.name.cmp(&b.name)));
    out
}

/// A duration as a person reads one on a timesheet: `3h40`, `45m`, `0m`.
pub fn hm(secs: u64) -> String {
    let mins = secs / 60;
    if mins < 60 {
        format!("{mins}m")
    } else {
        format!("{}h{:02}", mins / 60, mins % 60)
    }
}

/// The line under the sessions panel: today's busy time, and the accounts
/// that had some, most first. `None` before anything has counted today.
pub fn today_line(spans: &[Span], sep: &str) -> Option<String> {
    let totals = totals(spans);
    if totals.busy < 60 {
        return None;
    }
    let mut line = format!("today {}", hm(totals.busy));
    // One account is the whole day; saying it twice says nothing.
    if totals.accounts.len() > 1 {
        for a in totals.accounts.iter().filter(|a| a.busy >= 60) {
            let name = if a.account.is_empty() {
                "other"
            } else {
                &a.account
            };
            line.push_str(&format!("{sep}{name} {}", hm(a.busy)));
        }
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(project: &str, account: &str, ticket: &str, start: u64, end: u64) -> Span {
        Span {
            start: start * 60,
            end: end * 60,
            project: project.into(),
            path: format!("C:/code/{project}"),
            account: account.into(),
            ticket: ticket.into(),
            away: false,
            agent: String::new(),
        }
    }

    #[test]
    fn projects_at_once_each_count_and_busy_counts_the_clock() {
        let spans = [
            span("titan-time", "titan", "TT-671", 0, 60),
            span("demo", "titan", "", 30, 90),
            span("workflow", "personal", "", 0, 30),
        ];
        let t = totals(&spans);
        assert_eq!(t.busy, 90 * 60);
        let titan = &t.accounts[0];
        assert_eq!(titan.account, "titan");
        assert_eq!(titan.busy, 90 * 60, "an hour and a half went by");
        assert_eq!(
            titan.summed,
            120 * 60,
            "and two hours of project time in it"
        );
        assert_eq!(titan.projects[0].name, "demo");
        assert_eq!(titan.projects[1].tickets, [("TT-671".to_string(), 3600)]);
    }

    #[test]
    fn two_agents_in_one_folder_are_two_projects() {
        let agent = |name: &str, agent: &str, start, end| Span {
            path: "C:/code/pennyworth".into(),
            agent: agent.into(),
            ..span(name, "personal", "", start, end)
        };
        let spans = [
            agent("Hanz", "hanz", 0, 30),
            agent("Consuela", "consuela", 0, 10),
            agent("Pennyworth", "", 40, 45),
        ];
        let names: Vec<(String, u64)> = totals(&spans).accounts[0]
            .projects
            .iter()
            .map(|p| (p.name.clone(), p.secs / 60))
            .collect();
        assert_eq!(
            names,
            [
                ("Hanz".to_string(), 30),
                ("Consuela".to_string(), 10),
                ("Pennyworth".to_string(), 5)
            ]
        );
    }

    #[test]
    fn time_in_another_app_is_part_of_the_project_and_said_apart() {
        let mut away = span("titan-time", "titan", "", 30, 90);
        away.away = true;
        let spans = [span("titan-time", "titan", "", 0, 60), away];
        let p = &totals(&spans).accounts[0].projects[0];
        assert_eq!(p.secs, 90 * 60, "overlap counted once");
        assert_eq!(p.away, 60 * 60);
    }

    #[test]
    fn durations_read_the_way_a_timesheet_does() {
        assert_eq!(hm(0), "0m");
        assert_eq!(hm(45 * 60 + 59), "45m");
        assert_eq!(hm(3 * 3600 + 40 * 60), "3h40");
        assert_eq!(hm(10 * 3600 + 5 * 60), "10h05");
    }

    #[test]
    fn todays_line_names_the_accounts_only_when_there_is_more_than_one() {
        assert_eq!(today_line(&[], " - "), None);
        let one = [span("app", "titan", "", 0, 100)];
        assert_eq!(today_line(&one, " - ").as_deref(), Some("today 1h40"));
        let two = [
            span("app", "titan", "", 0, 100),
            span("wf", "personal", "", 0, 20),
        ];
        assert_eq!(
            today_line(&two, " - ").as_deref(),
            Some("today 1h40 - titan 1h40 - personal 20m")
        );
    }
}
