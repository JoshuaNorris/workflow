//! One project in several places (M3.27): which projects on different
//! machines are copies of one, and so are listed once.
//!
//! Two ways in. **Automatically**, when two machines' projects share where
//! their code lives online and are the same assistant in it, so the usual case
//! needs nothing done. **By hand**, for a project whose folder is not a
//! repository at all, which is how a StudioBox keeps a Mendix app. Either way
//! the copies can be told apart again, and that is written down too, so an
//! automatic link that was undone stays undone.
//!
//! What is written down names each copy by its machine, its folder and its
//! assistant, never by id: ids are a daemon's own counting and a host's change
//! with its place in the hosts file.
//!
//! A group never holds two copies from one machine. A folder of several
//! assistants is several projects with one home, and the namesake rule keeps
//! them apart; a project registered twice on one machine (on a checkout of
//! itself, say) is the other way two could meet, and the first one in wins.

use std::collections::BTreeMap;

use wf_core::links::{group, Copy};
pub use wf_core::links::{Links, Place};
use wf_core::proto::{EntityId, Project};

use super::World;
use crate::hosts::ids::{host_of, HostNo, LOCAL};

/// The linked projects, worked out again whenever a project or a link
/// changes. Only groups of two or more are here; every other project is its
/// own and is not mentioned.
#[derive(Clone, Default, Debug)]
pub struct Groups {
    /// Each grouped project's whole group, the copy it is listed as first.
    of: BTreeMap<EntityId, Vec<EntityId>>,
}

impl World {
    /// What a person decided about links, read from the file at startup.
    pub fn set_links(&mut self, links: Links) {
        self.links = links;
        self.regroup();
    }

    /// The links as the file has them now, when something else wrote it: an
    /// agent joining two projects (M3.31). False when they are what is here
    /// already, which is also what the app hears back after writing it itself.
    pub fn adopt_links(&mut self, links: Links) -> bool {
        if links == self.links {
            return false;
        }
        self.set_links(links);
        true
    }

    /// The links as they stand, for writing down.
    pub fn links(&self) -> &Links {
        &self.links
    }

    /// Whether the links changed since this was last asked, and so want
    /// writing down.
    pub fn take_links_changed(&mut self) -> bool {
        std::mem::take(&mut self.links_changed)
    }

    /// Every copy of this project, the one it is listed as first — or just
    /// the project, when it has no other.
    pub fn copies(&self, project: EntityId) -> Vec<EntityId> {
        self.groups
            .of
            .get(&project)
            .cloned()
            .unwrap_or_else(|| vec![project])
    }

    /// Whether this project is listed under another copy of it rather than
    /// as a row of its own.
    pub(super) fn listed_under_another(&self, project: EntityId) -> bool {
        self.groups
            .of
            .get(&project)
            .is_some_and(|g| g[0] != project)
    }

    /// The name of the machine a row is on, for saying so: a host's name, or
    /// `None` for this machine.
    pub fn machine_of(&self, id: EntityId) -> Option<&str> {
        match host_of(id.0) {
            LOCAL => None,
            host => self.hosts.get(&host).map(|h| h.name.as_str()),
        }
    }

    /// Which machine a session in a linked project runs on, when it is not
    /// this one: the one thing a session row under a linked entry must say,
    /// because the entry is no longer any one machine's.
    pub fn session_machine(&self, session: EntityId) -> Option<&str> {
        let project = self.project_of_session(session)?;
        (self.copies(project).len() > 1)
            .then(|| self.machine_of(session))
            .flatten()
    }

    /// Say these two projects are one, on different machines. Refused (false)
    /// for two on one machine, or for a link that would put two of one
    /// machine's projects in one group.
    pub fn link(&mut self, a: EntityId, b: EntityId) -> bool {
        let (a, b) = (self.places(a), self.places(b));
        if !self.links.join(&a, &b) {
            return false;
        }
        self.links_changed = true;
        self.regroup();
        true
    }

    /// Every copy of this project as the links file names it, this one first.
    fn places(&self, project: EntityId) -> Vec<Place> {
        let others = self.copies(project).into_iter().filter(|c| *c != project);
        std::iter::once(project)
            .chain(others)
            .filter_map(|c| self.copy_of(c))
            .collect()
    }

    /// Tell a linked project's copies apart again, every one from every other,
    /// and keep them apart even where their homes match.
    pub fn unlink(&mut self, project: EntityId) {
        let group = self.places(project);
        if group.len() < 2 {
            return;
        }
        self.links.split(&group);
        self.links_changed = true;
        self.regroup();
    }

    /// The projects this one could be linked to: on another machine, the same
    /// assistant, and in no group that already has a copy on this one's
    /// machine. The likely ones first — the same name, then the same home —
    /// then the rest by name.
    pub fn link_candidates(&self, project: EntityId) -> Vec<EntityId> {
        let Some(p) = self.project(project) else {
            return Vec::new();
        };
        let mine: Vec<HostNo> = self.copies(project).iter().map(|c| host_of(c.0)).collect();
        let mut found: Vec<&Project> = self
            .order
            .iter()
            .filter(|id| !self.listed_under_another(**id))
            .filter_map(|id| self.project(*id))
            .filter(|q| q.agent == p.agent)
            .filter(|q| {
                self.copies(q.id)
                    .iter()
                    .all(|c| !mine.contains(&host_of(c.0)))
            })
            .collect();
        let rank = |q: &Project| {
            let same_name = q.name.eq_ignore_ascii_case(&p.name);
            let same_home = !p.home.is_empty() && q.home == p.home;
            (!same_name, !same_home, q.name.to_lowercase())
        };
        found.sort_by_key(|q| rank(q));
        found.into_iter().map(|q| q.id).collect()
    }

    /// The machine a new task in this linked project last ran on, by host
    /// number, if it was written down and that machine is still in the file.
    pub fn last_machine(&self, project: EntityId) -> Option<HostNo> {
        let listed = self.copy_of(self.copies(project)[0])?;
        let name = &self.links.last.iter().find(|(c, _)| *c == listed)?.1;
        if name.is_empty() {
            return Some(LOCAL);
        }
        self.hosts
            .iter()
            .find(|(_, h)| h.name == *name)
            .map(|(n, _)| *n)
    }

    /// Note that a new task in this linked project ran on `copy`'s machine.
    pub fn ran_on(&mut self, copy: EntityId) {
        let group = self.copies(copy);
        if group.len() < 2 {
            return;
        }
        let (Some(listed), Some(at)) = (self.copy_of(group[0]), self.copy_of(copy)) else {
            return;
        };
        if self
            .links
            .last
            .iter()
            .any(|(c, m)| *c == listed && *m == at.machine)
        {
            return;
        }
        self.links.last.retain(|(c, _)| *c != listed);
        self.links.last.push((listed, at.machine));
        self.links_changed = true;
    }

    /// How the links file names this project.
    pub fn copy_of(&self, id: EntityId) -> Option<Place> {
        let p = self.project(id)?;
        Some(Place {
            machine: self.machine_of(id).unwrap_or_default().to_string(),
            path: p.path.clone(),
            agent: p.agent.clone(),
        })
    }

    /// What a session sits under: its project, or a checkout of it.
    pub fn parent_of(&self, session: EntityId) -> Option<EntityId> {
        match self.entities.get(&session) {
            Some(wf_core::proto::Entity::Session(s)) => Some(s.parent),
            _ => None,
        }
    }

    fn project_of_session(&self, session: EntityId) -> Option<EntityId> {
        let Some(wf_core::proto::Entity::Session(s)) = self.entities.get(&session) else {
            return None;
        };
        if self.project(s.parent).is_some() {
            return Some(s.parent);
        }
        self.worktree(s.parent).map(|w| w.project)
    }

    /// Work the groups out again from the projects and the links, by the
    /// rule in [`wf_core::links::group`]. The copy a group is listed as is
    /// this machine's when it has one, and otherwise the first in list order.
    pub(super) fn regroup(&mut self) {
        let found: Vec<(EntityId, Copy)> = self
            .order
            .iter()
            .filter_map(|id| {
                let p = self.project(*id)?;
                let place = self.copy_of(*id)?;
                Some((
                    *id,
                    Copy {
                        place,
                        home: p.home.clone(),
                    },
                ))
            })
            .collect();
        let copies: Vec<Copy> = found.iter().map(|(_, c)| c.clone()).collect();
        let mut of = BTreeMap::new();
        for members in group(&copies, &self.links) {
            let mut list: Vec<EntityId> = members.iter().map(|i| found[*i].0).collect();
            if let Some(here) = list.iter().position(|id| host_of(id.0) == LOCAL) {
                let here = list.remove(here);
                list.insert(0, here);
            }
            for id in &list {
                of.insert(*id, list.clone());
            }
        }
        self.groups = Groups { of };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness;
    use crate::hosts::ids::tag;
    use crate::model::Link;
    use wf_core::proto::{Entity, Event, Session};

    fn project(id: u64, name: &str, path: &str, home: &str, agent: &str) -> Entity {
        Entity::Project(Project {
            id: EntityId(id),
            name: name.into(),
            path: path.into(),
            isolated: false,
            account: String::new(),
            pinned: false,
            later: false,
            archived: false,
            priority: false,
            muted: false,
            elsewhere: 0,
            agent: agent.into(),
            home: home.into(),
        })
    }

    fn session(id: u64, parent: u64, name: &str, status: &str) -> Entity {
        Entity::Session(Session {
            id: EntityId(id),
            parent: EntityId(parent),
            name: name.into(),
            status: status.into(),
            permission_mode: None,
            model: None,
            updated: 0,
            waiting: false,
            muted: false,
        })
    }

    /// From the box, host 1.
    fn far(e: Entity) -> Entity {
        match crate::hosts::ids::tag_event(Event::Upserted(e), 1) {
            Event::Upserted(e) => e,
            _ => unreachable!(),
        }
    }

    const HOME: &str = "github.com/owner/app";

    fn world(here: Vec<Entity>, there: Vec<Entity>) -> World {
        let mut w = World::default();
        w.set_hosts(&["box".to_string()]);
        w.set_host_link(1, Link::Up);
        w.replace(here);
        w.replace_host(1, there.into_iter().map(far).collect());
        w
    }

    fn names(w: &World) -> Vec<String> {
        w.tree(harness::BUILTIN, false)
            .rows()
            .iter()
            .map(|r| r.label.clone())
            .collect()
    }

    #[test]
    fn copies_with_one_home_are_listed_once_with_every_machine_s_sessions() {
        let w = world(
            vec![
                project(1, "app", "C:/app", HOME, ""),
                session(2, 1, "near", "running"),
            ],
            vec![
                project(1, "app", "C:/app", HOME, ""),
                session(2, 1, "far", "running"),
            ],
        );
        let rows = names(&w);
        assert_eq!(rows[0], "app +box", "{rows:?}");
        assert!(rows.contains(&"near".into()) && rows.contains(&"far".into()));
        assert_eq!(rows.iter().filter(|r| r.starts_with("app")).count(), 1);
        assert_eq!(w.copies(EntityId(1)), [EntityId(1), tag(EntityId(1), 1)]);
        assert_eq!(w.session_machine(tag(EntityId(2), 1)), Some("box"));
        assert_eq!(
            w.session_machine(EntityId(2)),
            None,
            "this machine's says nothing"
        );
    }

    #[test]
    fn a_folder_of_assistants_links_only_namesakes_and_one_machine_never_twice() {
        let w = world(
            vec![
                project(1, "Pennyworth", "C:/p", HOME, ""),
                project(2, "Hanz", "C:/p", HOME, "hanz"),
                project(3, "app copy", "C:/app-2", HOME, ""),
            ],
            vec![
                project(1, "Hanz", "D:/p", HOME, "hanz"),
                project(2, "Pennyworth", "D:/p", HOME, ""),
            ],
        );
        let hanz_far = tag(EntityId(1), 1);
        assert_eq!(w.copies(EntityId(2)), [EntityId(2), hanz_far]);
        assert_eq!(w.copies(EntityId(1)), [EntityId(1), tag(EntityId(2), 1)]);
        // Two of this machine's share that home and assistant; the first in
        // the list has the box's copy, and the second stays its own.
        assert_eq!(w.copies(EntityId(3)), [EntityId(3)]);
    }

    #[test]
    fn links_written_by_something_else_are_taken_up_and_not_written_back() {
        let mut w = world(
            vec![project(1, "Titan Time", "C:/tt", "", "")],
            vec![project(1, "Titan Time", "C:/tt", "", "")],
        );
        let place = |machine: &str| Place {
            machine: machine.into(),
            path: "C:/tt".into(),
            agent: String::new(),
        };
        let mut links = Links::default();
        assert!(links.join(&[place("")], &[place("box")]));
        assert!(w.adopt_links(links.clone()));
        assert_eq!(w.copies(EntityId(1)).len(), 2);
        assert!(!w.adopt_links(links), "the same again is nothing new");
        assert!(!w.take_links_changed());
    }

    #[test]
    fn copies_with_no_home_are_linked_by_hand_and_unlinked_for_good() {
        let mut w = world(
            vec![project(1, "Titan Time", "C:/tt", "", "")],
            vec![project(1, "Titan Time", "C:/tt", "", "")],
        );
        let there = tag(EntityId(1), 1);
        assert_eq!(w.copies(EntityId(1)).len(), 1, "nothing to match on");
        assert_eq!(w.link_candidates(EntityId(1)), [there]);
        assert!(w.link(EntityId(1), there));
        assert!(w.take_links_changed());
        assert_eq!(
            w.copies(there),
            [EntityId(1), there],
            "listed as this machine's"
        );
        assert!(
            w.link_candidates(EntityId(1)).is_empty(),
            "already has a copy there"
        );

        // The links survive the app closing: they name copies, not ids.
        let kept = w.links().clone();
        let mut again = world(
            vec![project(7, "Titan Time", "C:/tt", "", "")],
            vec![project(9, "Titan Time", "C:/tt", "", "")],
        );
        again.set_links(kept);
        assert_eq!(again.copies(EntityId(7)).len(), 2);

        w.unlink(EntityId(1));
        assert_eq!(w.copies(EntityId(1)).len(), 1);
    }

    #[test]
    fn an_automatic_link_that_was_undone_stays_undone_until_linked_again() {
        let mut w = world(
            vec![project(1, "app", "C:/app", HOME, "")],
            vec![project(1, "app", "C:/app", HOME, "")],
        );
        let there = tag(EntityId(1), 1);
        w.unlink(EntityId(1));
        assert_eq!(w.copies(EntityId(1)).len(), 1);
        // The box answering again does not bring it back.
        w.replace_host(1, vec![far(project(1, "app", "C:/app", HOME, ""))]);
        assert_eq!(w.copies(EntityId(1)).len(), 1);
        assert!(w.link(EntityId(1), there));
        assert_eq!(w.copies(EntityId(1)).len(), 2);
    }

    #[test]
    fn told_apart_stays_apart_when_a_third_machine_has_a_copy() {
        let mut w = world(
            vec![project(1, "app", "C:/app", HOME, "")],
            vec![project(1, "app", "C:/app", HOME, "")],
        );
        w.unlink(EntityId(1));
        w.set_hosts(&["box".to_string(), "other".to_string()]);
        w.replace_host(1, vec![far(project(1, "app", "C:/app", HOME, ""))]);
        let third = match crate::hosts::ids::tag_event(
            Event::Upserted(project(1, "app", "C:/app", HOME, "")),
            2,
        ) {
            Event::Upserted(e) => e,
            _ => unreachable!(),
        };
        w.replace_host(2, vec![third]);
        assert!(
            !w.copies(EntityId(1)).contains(&tag(EntityId(1), 1)),
            "{:?}",
            w.copies(EntityId(1))
        );
    }

    #[test]
    fn a_third_machine_s_copy_joins_two_already_linked_and_old_splits_go() {
        let mut w = world(
            vec![project(1, "app", "C:/app", HOME, "")],
            vec![project(1, "app", "C:/app", HOME, "")],
        );
        w.set_hosts(&["box".to_string(), "other".to_string()]);
        let third = match crate::hosts::ids::tag_event(
            Event::Upserted(project(1, "app", "C:/app", HOME, "")),
            2,
        ) {
            Event::Upserted(e) => e,
            _ => unreachable!(),
        };
        w.replace_host(1, vec![far(project(1, "app", "C:/app", HOME, ""))]);
        w.replace_host(2, vec![third]);
        let (box_copy, other_copy) = (tag(EntityId(1), 1), tag(EntityId(1), 2));
        assert_eq!(w.copies(EntityId(1)).len(), 3, "one home, three machines");
        w.unlink(EntityId(1));
        assert_eq!(w.links().apart.len(), 3);

        assert!(w.link(EntityId(1), box_copy));
        assert_eq!(
            w.link_candidates(EntityId(1)),
            [other_copy],
            "the third is offered from the linked entry"
        );
        assert!(w.link(EntityId(1), other_copy));
        assert_eq!(w.copies(EntityId(1)).len(), 3);
        assert!(w.links().apart.is_empty(), "{:?}", w.links().apart);
    }

    #[test]
    fn projects_in_one_repository_find_the_copy_in_a_folder_of_their_name() {
        let w = world(
            vec![
                project(1, "wf-tui", "C:/w/crates/wf-tui", HOME, ""),
                project(2, "Workflow", "C:/w/Workflow", HOME, ""),
            ],
            vec![project(1, "Workflow", "D:/Workflow", HOME, "")],
        );
        assert_eq!(w.copies(EntityId(2)), [EntityId(2), tag(EntityId(1), 1)]);
        assert_eq!(w.copies(EntityId(1)), [EntityId(1)]);
    }

    #[test]
    fn a_linked_project_is_archived_only_when_every_copy_is() {
        let mut here = project(1, "app", "C:/app", HOME, "");
        if let Entity::Project(p) = &mut here {
            p.archived = true;
        }
        let w = world(vec![here], vec![project(1, "app", "C:/app", HOME, "")]);
        assert_eq!(
            w.bands(EntityId(1), harness::BUILTIN, false),
            [super::super::Band::Current]
        );
    }

    #[test]
    fn a_linked_project_runs_when_any_machine_has_something_going() {
        let w = world(
            vec![project(1, "app", "C:/app", HOME, "")],
            vec![
                project(1, "app", "C:/app", HOME, ""),
                session(2, 1, "far", "running"),
            ],
        );
        assert_eq!(
            w.bands(EntityId(1), harness::BUILTIN, false),
            [super::super::Band::Running]
        );
    }

    #[test]
    fn the_likely_copy_is_offered_first() {
        let w = world(
            vec![project(1, "Titan Time", "C:/tt", "", "")],
            vec![
                project(1, "Another", "C:/a", "", ""),
                project(2, "titan time", "C:/tt", "", ""),
                project(3, "Bravo", "C:/b", "", ""),
            ],
        );
        let names: Vec<String> = w
            .link_candidates(EntityId(1))
            .into_iter()
            .map(|id| w.project(id).unwrap().name.clone())
            .collect();
        assert_eq!(names, ["titan time", "Another", "Bravo"]);
    }

    #[test]
    fn the_machine_a_task_last_ran_on_is_remembered() {
        let mut w = world(
            vec![project(1, "app", "C:/app", HOME, "")],
            vec![project(1, "app", "C:/app", HOME, "")],
        );
        assert_eq!(w.last_machine(EntityId(1)), None);
        w.ran_on(tag(EntityId(1), 1));
        assert_eq!(w.last_machine(EntityId(1)), Some(1));
        assert!(w.take_links_changed());
        w.ran_on(EntityId(1));
        assert_eq!(w.last_machine(EntityId(1)), Some(LOCAL));
    }
}
