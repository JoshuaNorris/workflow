//! Every machine's time as one (M3.28): the spans this machine's record says,
//! and those each box's copy says, counted as if one record had kept them all.
//!
//! Two steps. **A copy of a project is the project**: a box's span in a
//! project that is linked to one here ([`wf_core::links`]) is renamed to the
//! copy the app lists it as — this machine's, when it has one. **And a minute
//! is counted once**: spans of one project, ticket and kind are joined where
//! they overlap, whichever machine each came from, and time a project was
//! marked as in another app gives way nobody else's minutes, as it does on
//! one machine ([`super::tally`]).

use std::collections::{BTreeMap, HashMap};

use wf_core::links::{group, Copy, Links, Place};
use wf_core::proto::Span;

use super::far::FarProject;
use super::tally::{minus, union};

/// One machine's part: its name (empty for this one), its projects, and the
/// spans its record says.
pub struct Part {
    pub machine: String,
    pub projects: Vec<FarProject>,
    pub spans: Vec<Span>,
}

/// All the parts as one list of spans, earliest first.
pub fn together(parts: Vec<Part>, links: &Links) -> Vec<Span> {
    let mut copies: Vec<(Copy, String)> = Vec::new();
    for part in &parts {
        for p in &part.projects {
            copies.push((
                Copy {
                    place: Place {
                        machine: part.machine.clone(),
                        path: p.path.clone(),
                        agent: p.agent.clone(),
                    },
                    home: p.home.clone(),
                },
                p.name.clone(),
            ));
        }
    }
    let plain: Vec<Copy> = copies.iter().map(|(c, _)| c.clone()).collect();
    // Each copy that is listed under another, and the copy it is listed as.
    let mut listed: BTreeMap<Place, (Place, String)> = BTreeMap::new();
    for members in group(&plain, links) {
        let head = members
            .iter()
            .copied()
            .find(|i| plain[*i].place.machine.is_empty())
            .unwrap_or(members[0]);
        let (as_place, as_name) = (plain[head].place.clone(), copies[head].1.clone());
        for i in members.into_iter().filter(|i| *i != head) {
            listed.insert(plain[i].place.clone(), (as_place.clone(), as_name.clone()));
        }
    }
    let mut spans = Vec::new();
    for part in parts {
        for mut span in part.spans {
            let here = Place {
                machine: part.machine.clone(),
                path: span.path.clone(),
                agent: span.agent.clone(),
            };
            if let Some((place, name)) = listed.get(&here) {
                span.path = place.path.clone();
                span.agent = place.agent.clone();
                span.project = name.clone();
            }
            spans.push(span);
        }
    }
    merge(spans)
}

/// What a span is counted under: a project (folder and agent), the ticket,
/// and whether the work was in another app.
type Key = (String, String, String, bool);

/// Spans of one project, ticket and kind joined where they overlap or touch,
/// and a project's ordinary time cut wherever it was marked as in another app.
/// The name and account are those of the latest-ending span joined.
pub fn merge(spans: Vec<Span>) -> Vec<Span> {
    let mut groups: HashMap<Key, (Span, Vec<(u64, u64)>)> = HashMap::new();
    for span in spans {
        let key = (
            span.path.clone(),
            span.agent.clone(),
            span.ticket.clone(),
            span.away,
        );
        let group = groups
            .entry(key)
            .or_insert_with(|| (span.clone(), Vec::new()));
        if span.end >= group.0.end {
            group.0 = span.clone();
        }
        group.1.push((span.start, span.end));
    }
    let mut elsewhere: HashMap<(String, String), Vec<(u64, u64)>> = HashMap::new();
    for ((path, agent, _, away), (_, stretches)) in &groups {
        if *away {
            elsewhere
                .entry((path.clone(), agent.clone()))
                .or_default()
                .extend(stretches.iter().copied());
        }
    }
    let elsewhere: HashMap<_, _> = elsewhere.into_iter().map(|(k, s)| (k, union(s))).collect();
    let mut out = Vec::new();
    for ((path, agent, _, away), (like, stretches)) in groups {
        let mut stretches = union(stretches);
        if !away {
            if let Some(cuts) = elsewhere.get(&(path, agent)) {
                stretches = minus(&stretches, cuts);
            }
        }
        for (start, end) in stretches {
            out.push(Span {
                start,
                end,
                ..like.clone()
            });
        }
    }
    out.sort_by(|a, b| (a.start, &a.path, &a.agent).cmp(&(b.start, &b.path, &b.agent)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start: u64, end: u64, path: &str, name: &str, away: bool) -> Span {
        Span {
            start,
            end,
            project: name.into(),
            path: path.into(),
            account: "titan".into(),
            ticket: String::new(),
            away,
            agent: String::new(),
        }
    }

    fn project(name: &str, path: &str, home: &str) -> FarProject {
        FarProject {
            name: name.into(),
            path: path.into(),
            agent: String::new(),
            home: home.into(),
        }
    }

    #[test]
    fn a_linked_project_s_time_on_a_box_is_its_time_here_and_a_minute_counts_once() {
        let here = Part {
            machine: String::new(),
            projects: vec![project(
                "merger-app",
                "C:/code/merger-app",
                "github.com/m/app",
            )],
            spans: vec![span(100, 200, "C:/code/merger-app", "merger-app", false)],
        };
        let there = Part {
            machine: "merger-box".into(),
            projects: vec![
                project("merger-app", "/home/josh/merger-app", "github.com/m/app"),
                project("scratch", "/home/josh/scratch", ""),
            ],
            spans: vec![
                span(150, 300, "/home/josh/merger-app", "merger-app", false),
                span(400, 500, "/home/josh/scratch", "scratch", false),
            ],
        };
        let spans = together(vec![here, there], &Links::default());
        let seen: Vec<(u64, u64, &str)> = spans
            .iter()
            .map(|s| (s.start, s.end, s.path.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (100, 300, "C:/code/merger-app"),
                (400, 500, "/home/josh/scratch")
            ]
        );
    }

    #[test]
    fn time_in_another_app_on_one_machine_is_not_also_a_session_s_on_another() {
        let spans = merge(vec![
            span(0, 600, "C:/Mendix/TT", "Titan Time", false),
            span(100, 300, "C:/Mendix/TT", "Titan Time", true),
        ]);
        let seen: Vec<(u64, u64, bool)> = spans.iter().map(|s| (s.start, s.end, s.away)).collect();
        assert_eq!(seen, [(0, 100, false), (100, 300, true), (300, 600, false)]);
    }
}
