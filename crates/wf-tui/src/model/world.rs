//! What the daemon has said exists: the entities from the last snapshot, with
//! every change since applied.
//!
//! Flat, as they arrive. The tree is derived from this — never edited — so a
//! delta is "change the world, rebuild the tree", and the selection and folds
//! carry across by key ([`Tree::replace`]).

use std::collections::{BTreeMap, BTreeSet};

use wf_core::proto::{Entity, EntityId, Project, Session, Worktree};

use crate::harness::{Harness, StatusId};
use crate::hosts::ids::{host_of, HostNo, LOCAL};
use crate::model::tree::{NodeKind, Tree, TreeBuilder};
mod hosts;
mod links;

pub use hosts::{HostLine, HostState, Remembered};
pub use links::{Links, Place};

/// The groups the projects are listed in, top to bottom.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Band {
    /// Something going in it.
    Running,
    /// Nothing going, and not put away.
    Current,
    /// Put away for later, and nothing going.
    Later,
    /// Archived: in the folder at the very bottom, whatever it has.
    Archived,
}

#[derive(Default)]
pub struct World {
    /// By id, for looking one up.
    entities: BTreeMap<EntityId, Entity>,
    /// The projects, in the order the tree shows them: the daemon's, which is
    /// the one somebody chose — not creation order, which is only where a new
    /// one starts. With other machines in the list, this machine's projects
    /// come first and each host's follow, each in its own daemon's order:
    /// nothing could keep an order that interleaves two machines.
    order: Vec<EntityId>,
    /// The other machines, by number. Empty without a hosts file, and then
    /// nothing below behaves any differently from before there were hosts.
    hosts: BTreeMap<HostNo, HostLine>,
    /// The other machines whose rows changed since they were last handed out
    /// to be remembered. Only machines that have answered this run: rows that
    /// were themselves remembered are not news.
    unsaved: BTreeSet<HostNo>,
    /// What a person decided about which projects are copies of one
    /// (M3.27), and whether that changed since it was last written down.
    links: Links,
    links_changed: bool,
    /// The linked projects, worked out from the projects and the links.
    groups: links::Groups,
}

impl World {
    /// This machine's daemon's whole word on what exists.
    pub fn replace(&mut self, entities: Vec<Entity>) {
        self.replace_host(LOCAL, entities);
    }

    /// One daemon's whole word on what exists — that daemon's rows, and only
    /// those: a host's snapshot says nothing about this machine's projects.
    pub fn replace_host(&mut self, host: HostNo, entities: Vec<Entity>) {
        if let Some(line) = self.hosts.get_mut(&host) {
            line.seen = true;
            self.unsaved.insert(host);
        }
        self.place(host, entities);
    }

    /// One machine's rows in place of whatever it had.
    fn place(&mut self, host: HostNo, entities: Vec<Entity>) {
        self.entities.retain(|id, _| host_of(id.0) != host);
        self.order.retain(|id| host_of(id.0) != host);
        for e in entities {
            if matches!(e, Entity::Project(_)) && !self.order.contains(&e.id()) {
                self.order.push(e.id());
            }
            self.entities.insert(e.id(), e);
        }
        self.group();
        self.regroup();
    }

    pub fn upsert(&mut self, entity: Entity) {
        self.touched(entity.id());
        let project = matches!(entity, Entity::Project(_));
        if project && !self.order.contains(&entity.id()) {
            self.order.push(entity.id());
            self.group();
        }
        self.entities.insert(entity.id(), entity);
        // A project's home can arrive after its row, when its repository is
        // first looked at; that is when it finds its other copies.
        if project {
            self.regroup();
        }
    }

    /// This machine's projects first, then each host's, without changing the
    /// order within any one of them. Nothing to do without hosts.
    fn group(&mut self) {
        self.order.sort_by_key(|id| host_of(id.0));
    }

    /// Whether this entity's daemon is not answering. This machine's says so
    /// through `offline`, which the model holds; a host's through its line.
    fn unreachable(&self, id: EntityId, offline: bool) -> bool {
        match host_of(id.0) {
            LOCAL => offline,
            host => self.hosts.get(&host).is_some_and(|h| h.trouble().is_some()),
        }
    }

    pub fn remove(&mut self, id: EntityId) {
        self.touched(id);
        self.order.retain(|p| *p != id);
        if let Some(Entity::Project(_)) = self.entities.remove(&id) {
            self.regroup();
        }
    }

    /// The projects, first to last.
    pub fn project_order(&self) -> Vec<EntityId> {
        self.order.clone()
    }

    /// Show the projects in this order. One not named keeps its place after
    /// the ones that are, and a name that is not a project here is ignored.
    pub fn set_project_order(&mut self, order: &[EntityId]) {
        for id in order {
            self.touched(*id);
        }
        let mut next: Vec<EntityId> = Vec::with_capacity(self.order.len());
        for id in order {
            if self.order.contains(id) && !next.contains(id) {
                next.push(*id);
            }
        }
        for id in &self.order {
            if !next.contains(id) {
                next.push(*id);
            }
        }
        self.order = next;
        self.group();
        self.regroup();
    }

    /// Move a project one place up or down the list. False at either end, or
    /// for something that is not a project.
    ///
    /// "Place" means among the projects between the same two lines: the next
    /// one in the same group. Swapping with a neighbour across a line would
    /// change nothing anyone can see, because the sessions and the later mark
    /// decide the group.
    pub fn shift_project(
        &mut self,
        id: EntityId,
        down: bool,
        harness: &'static dyn Harness,
        offline: bool,
    ) -> bool {
        let Some(at) = self.order.iter().position(|p| *p == id) else {
            return false;
        };
        let band = self.band(id, harness, offline);
        // The archive is by name, so there is no place in it to move to.
        if band == Band::Archived {
            return false;
        }
        // And on the same machine: each daemon keeps its own projects' order,
        // and none of them can keep one placed among another machine's.
        let host = host_of(id.0);
        // A copy listed under another machine's has no row to move past.
        let same = |i: &usize| {
            let other = self.order[*i];
            host_of(other.0) == host
                && !self.listed_under_another(other)
                && self.band(other, harness, offline) == band
        };
        let to = if down {
            (at + 1..self.order.len()).find(same)
        } else {
            (0..at).rev().find(same)
        };
        let Some(to) = to else {
            return false;
        };
        let moved = self.order.remove(at);
        self.order.insert(to, moved);
        true
    }

    /// Which group a project is listed in. Something running outranks the
    /// later mark: a project somebody put away for later that has a session
    /// going again is listed with the others that do, and goes back below the
    /// line when it stops. Nothing outranks the archive — starting a session
    /// takes a project out of it, and what is left running in one is a
    /// conversation open in another window, which is not a reason to list it.
    pub fn band(&self, project: EntityId, harness: &'static dyn Harness, offline: bool) -> Band {
        // A linked project is archived when every copy is: starting a task in
        // one copy takes that copy out, and the entry with it (M3.27).
        let copies = self.copies(project);
        if copies
            .iter()
            .all(|c| self.project(*c).is_some_and(|p| p.archived))
        {
            Band::Archived
        } else if self.is_active(project, harness, offline) {
            Band::Running
        } else if self.project(project).is_some_and(|p| p.later) {
            Band::Later
        } else {
            Band::Current
        }
    }

    /// Whether this project has a session that is not waiting, as the tree
    /// would draw it. Those projects sit above the line; a project with no
    /// sessions, or only waiting ones, sits below it.
    pub fn is_active(
        &self,
        project: EntityId,
        harness: &'static dyn Harness,
        offline: bool,
    ) -> bool {
        // Any copy's: a linked project is running when any machine has
        // something going in it.
        let copies = self.copies(project);
        self.entities.values().any(|e| match e {
            Entity::Session(s) if copies.iter().any(|c| self.belongs_to(s.parent, *c)) => {
                self.status_of(harness, s, offline) != crate::harness::WAITING
            }
            _ => false,
        })
    }

    pub fn contains(&self, id: EntityId) -> bool {
        self.entities.contains_key(&id)
    }

    /// A worktree in full. The tree carries a name and a status, which is all
    /// drawing needs; whether we may remove a checkout is not a drawing
    /// question, and the answer is only here.
    pub fn worktree(&self, id: EntityId) -> Option<&Worktree> {
        match self.entities.get(&id) {
            Some(Entity::Worktree(w)) => Some(w),
            _ => None,
        }
    }

    /// A project in full. The tree carries a name; whether the project is set
    /// up for a checkout per task is not a drawing question.
    pub fn project(&self, id: EntityId) -> Option<&Project> {
        match self.entities.get(&id) {
            Some(Entity::Project(p)) => Some(p),
            _ => None,
        }
    }

    /// The checkout a session runs in, when it runs in one rather than in the
    /// project's own folder. The tree no longer has a row for it, so this is
    /// how "put this task's checkout away" finds it.
    pub fn checkout_of(&self, session: EntityId) -> Option<&Worktree> {
        let Some(Entity::Session(Session { parent, .. })) = self.entities.get(&session) else {
            return None;
        };
        self.worktree(*parent)
    }

    /// Whether this session carries the waiting mark, whatever it is drawn as.
    pub fn is_waiting(&self, session: EntityId) -> bool {
        matches!(
            self.entities.get(&session),
            Some(Entity::Session(Session { waiting: true, .. }))
        )
    }

    /// Whether this session or project was muted. Muting is about sound alone,
    /// so nothing else in the model reads it: only the mark and the toggle.
    pub fn is_muted(&self, id: EntityId) -> bool {
        matches!(
            self.entities.get(&id),
            Some(Entity::Session(Session { muted: true, .. }))
                | Some(Entity::Project(Project { muted: true, .. }))
        )
    }

    /// What a session is under its waiting mark: the status the daemon sent,
    /// not the one the tree draws. A saved conversation marked as waiting is
    /// drawn as waiting and is still a saved conversation, with nothing
    /// running behind it to attach to.
    pub fn unmarked(&self, harness: &'static dyn Harness, session: EntityId) -> Option<StatusId> {
        match self.entities.get(&session) {
            Some(Entity::Session(s)) => Some(resolve(harness, &s.status)),
            _ => None,
        }
    }

    /// How many checkouts under this project this app cut, and so may put
    /// away. What the forget confirmation needs to know before it can offer
    /// anything: a project with none keeps the dialog it has always had.
    pub fn ours_under(&self, project: EntityId) -> usize {
        self.entities
            .values()
            .filter(|e| matches!(e, Entity::Worktree(w) if w.project == project && w.ours))
            .count()
    }

    /// The tree to show. `offline` shows every session as disconnected: the
    /// last word from the daemon is not a status anyone should trust once the
    /// daemon has stopped answering.
    ///
    /// The harness comes in rather than being reached for, because it decides
    /// what the wire's status strings mean — and what "disconnected" is called
    /// in its own vocabulary.
    ///
    /// **A project, and under it every conversation it has — one level, newest
    /// first.** A checkout is where a session happens to run, not something
    /// there is a reason to pick between, so it has no row: a session in one is
    /// listed under its project like any other. The daemon still has the
    /// checkout and [`World::checkout_of`] still finds it.
    pub fn tree(&self, harness: &'static dyn Harness, offline: bool) -> Tree {
        let mut b = TreeBuilder::new().harness(harness);
        // Three groups, two lines, and a folder. First: a project with a
        // session that is not waiting. Then the ones with nothing going that
        // are still current, and the other machines with nothing listed. Then,
        // under a line of its own, the ones somebody put away for later. Each
        // group keeps the order the projects were put in, and a line is only
        // drawn between two groups that both have something in them. Below
        // everything, the archive folder.
        let mut groups: [Vec<&Project>; 4] = Default::default();
        // A linked project once, as the copy it is listed as (M3.27).
        let listed = self
            .order
            .iter()
            .filter(|id| !self.listed_under_another(**id));
        for p in listed.filter_map(|id| self.project(*id)) {
            groups[self.band(p.id, harness, offline) as usize].push(p);
        }
        let [running, current, later, mut archived] = groups;
        // The archive is somewhere to look things up, not a list anyone keeps
        // in an order, so it is always by name: case set aside, then the
        // account, then the id so two of the same name never swap places.
        archived.sort_by_cached_key(|p| (p.name.to_lowercase(), p.account.to_lowercase(), p.id.0));
        for p in &running {
            self.project_rows(&mut b, harness, p, None, offline);
        }
        let missing = self.hosts_without_projects();
        let middle = !current.is_empty() || !missing.is_empty();
        if !running.is_empty() && middle {
            b.divider("");
        }
        for p in &current {
            self.project_rows(&mut b, harness, p, None, offline);
        }
        for (host, line) in missing {
            Self::placeholder(&mut b, host, line);
        }
        if !later.is_empty() && (!running.is_empty() || middle) {
            b.divider("later");
        }
        for p in &later {
            self.project_rows(&mut b, harness, p, None, offline);
        }
        // Last of all, the archive: one row, there only when something is in
        // it, with the archived projects inside to open like any other.
        if !archived.is_empty() {
            let folder = b.folder("archive");
            for p in &archived {
                self.project_rows(&mut b, harness, p, Some(folder), offline);
            }
        }
        b.build()
    }

    /// A project and, under it, its conversations: a root of its own, or
    /// inside the archive folder.
    fn project_rows(
        &self,
        b: &mut TreeBuilder,
        harness: &'static dyn Harness,
        p: &Project,
        folder: Option<crate::model::tree::NodeId>,
        offline: bool,
    ) {
        // Which account it runs as, beside its name: the same folder name
        // under two accounts is two different lists.
        let mut label = if p.account.is_empty() {
            p.name.clone()
        } else {
            format!("{} ({})", p.name, p.account)
        };
        // A project on another machine says which, quietly, and says so when
        // that machine is not answering, or is out of date.
        if let Some(line) = self.hosts.get(&host_of(p.id.0)) {
            label.push_str(&format!(" @{}", line.name));
            if let Some(trouble) = line.trouble() {
                label.push_str(&format!(" ({trouble})"));
            }
        }
        // And every other machine it is on, the same way (M3.27).
        let copies = self.copies(p.id);
        for other in &copies[1..] {
            let Some(line) = self.hosts.get(&host_of(other.0)) else {
                label.push_str(" +here");
                continue;
            };
            label.push_str(&format!(" +{}", line.name));
            if let Some(trouble) = line.trouble() {
                label.push_str(&format!(" ({trouble})"));
            }
        }
        let node = b.keyed(p.id.0, folder, NodeKind::Project, &label, None);
        let mut sessions: Vec<&Session> = self
            .entities
            .values()
            .filter_map(|e| match e {
                Entity::Session(s) if copies.iter().any(|c| self.belongs_to(s.parent, *c)) => {
                    Some(s)
                }
                _ => None,
            })
            .collect();
        // Most recently moved first; ties are the newer row, which is the
        // order a person started them in, backwards. `updated` is 0 for a
        // row nobody dated, and those sink below ones somebody did.
        sessions.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
        for s in sessions {
            self.session_row(b, harness, s, node, offline);
        }
    }

    /// Whether something's parent is this project, or a checkout of it.
    fn belongs_to(&self, parent: EntityId, project: EntityId) -> bool {
        parent == project || self.worktree(parent).is_some_and(|w| w.project == project)
    }

    fn session_row(
        &self,
        b: &mut TreeBuilder,
        harness: &'static dyn Harness,
        s: &Session,
        node: crate::model::tree::NodeId,
        offline: bool,
    ) {
        let status = self.status_of(harness, s, offline);
        let row = b.keyed(s.id.0, Some(node), NodeKind::Session, &s.name, Some(status));
        b.launched_with(row, s.permission_mode.as_deref(), s.model.as_deref());
    }

    /// What the tree draws for this session: the one answer both the dot and
    /// the side of the line are read from.
    fn status_of(&self, harness: &'static dyn Harness, s: &Session, offline: bool) -> StatusId {
        if self.unreachable(s.id, offline) {
            harness.disconnected().id
        } else if s.waiting && covers(&s.status) {
            crate::harness::WAITING
        } else {
            resolve(harness, &s.status)
        }
    }
}

/// The states a waiting mark paints over: all but running and gone. A mark set
/// earlier must not hide news, and cannot: the daemon clears it on working and
/// on a new question, and a turn works before it fails — so a marked broken or
/// asking row was marked by someone who saw it (a usage limit to wait out).
fn covers(status: &str) -> bool {
    use wf_core::status;
    matches!(
        status,
        status::FRESH
            | status::FINISHED
            | status::FINISHED_UNREAD
            | status::STALLED
            | status::FAILED
            | status::NEEDS_FEEDBACK
            | status::PAST
    )
}

/// The wire carries a status as a string; the harness's table holds
/// `&'static str`s. An id the harness does not know becomes its lowest-ranked
/// one, which is the same answer `Harness::status` gives.
fn resolve(harness: &'static dyn Harness, id: &str) -> StatusId {
    harness
        .statuses()
        .iter()
        .find(|k| k.id == id)
        .map_or_else(|| harness.unknown().id, |k| k.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness;
    use crate::hosts::ids::tag;
    use crate::model::Link;
    use wf_core::proto::{Project, Session, Worktree};

    fn project(id: u64, name: &str) -> Entity {
        Entity::Project(Project {
            id: EntityId(id),
            name: name.into(),
            path: String::new(),
            isolated: false,
            account: String::new(),
            pinned: false,
            later: false,
            archived: false,
            priority: false,
            muted: false,
            elsewhere: 0,
            agent: String::new(),
            home: String::new(),
        })
    }

    fn worktree(id: u64, project: u64, name: &str) -> Entity {
        Entity::Worktree(Worktree {
            id: EntityId(id),
            project: EntityId(project),
            name: name.into(),
            path: String::new(),
            ours: true,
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
            waiting: false,
            muted: false,
            updated: 0,
        })
    }

    fn dated(id: u64, parent: u64, name: &str, updated: u64) -> Entity {
        match session(id, parent, name, "saved") {
            Entity::Session(s) => Entity::Session(Session { updated, ..s }),
            other => other,
        }
    }

    fn labels(tree: &Tree) -> Vec<(u8, String)> {
        tree.rows()
            .iter()
            .map(|r| (r.depth, r.label.clone()))
            .collect()
    }

    #[test]
    fn a_project_lists_its_sessions_and_the_checkout_between_is_not_a_row() {
        let mut world = World::default();
        world.replace(vec![
            project(1, "workflow"),
            worktree(2, 1, "feat/x"),
            session(3, 2, "in a worktree", "running"),
            session(4, 1, "in the checkout", "fresh"),
        ]);
        let tree = world.tree(harness::BUILTIN, false);
        // Newest row first when nobody has dated either.
        assert_eq!(
            labels(&tree),
            [
                (0, "workflow".to_string()),
                (1, "in the checkout".to_string()),
                (1, "in a worktree".to_string()),
            ]
        );
        // The checkout is still findable from the session that runs in it.
        assert_eq!(
            world.checkout_of(EntityId(3)).map(|w| w.name.as_str()),
            Some("feat/x")
        );
        assert!(world.checkout_of(EntityId(4)).is_none());
    }

    #[test]
    fn the_most_recently_moved_conversation_is_first() {
        let mut world = World::default();
        world.replace(vec![
            project(1, "p"),
            dated(2, 1, "old", 100),
            dated(3, 1, "newest", 300),
            dated(4, 1, "middle", 200),
        ]);
        let names: Vec<_> = labels(&world.tree(harness::BUILTIN, false))
            .into_iter()
            .skip(1)
            .map(|(_, l)| l)
            .collect();
        assert_eq!(names, ["newest", "middle", "old"]);
    }

    #[test]
    fn projects_are_listed_in_the_order_they_were_put_in() {
        let mut world = World::default();
        world.replace(vec![project(1, "a"), project(2, "b"), project(3, "c")]);
        assert!(world.shift_project(EntityId(3), false, harness::BUILTIN, false));
        assert!(world.shift_project(EntityId(3), false, harness::BUILTIN, false));
        let names: Vec<_> = labels(&world.tree(harness::BUILTIN, false))
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(names, ["c", "a", "b"]);
        // The ends are the ends.
        assert!(!world.shift_project(EntityId(3), false, harness::BUILTIN, false));
        assert!(!world.shift_project(EntityId(2), true, harness::BUILTIN, false));
        // A project added later starts at the bottom, wherever the rest are.
        world.upsert(project(4, "d"));
        assert_eq!(world.project_order().last(), Some(&EntityId(4)));
        // And an order that leaves one out does not lose it.
        world.set_project_order(&[EntityId(2), EntityId(9)]);
        assert_eq!(
            world.project_order(),
            [EntityId(2), EntityId(3), EntityId(1), EntityId(4)]
        );
    }

    fn put_away(id: u64, name: &str) -> Entity {
        match project(id, name) {
            Entity::Project(p) => Entity::Project(Project { later: true, ..p }),
            other => other,
        }
    }

    #[test]
    fn a_project_put_away_for_later_is_under_a_line_of_its_own() {
        let mut world = World::default();
        world.replace(vec![
            put_away(1, "shelved"),
            project(2, "this week"),
            project(3, "busy"),
            session(4, 3, "going", "running"),
            put_away(5, "busy again"),
            session(6, 5, "back on it", "running"),
        ]);
        let names: Vec<_> = labels(&world.tree(harness::BUILTIN, false))
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        // Something running outranks the mark, and each line is drawn once.
        assert_eq!(
            names,
            [
                "busy",
                "going",
                "busy again",
                "back on it",
                "",
                "this week",
                "later",
                "shelved"
            ]
        );
        // A project only moves among the ones between the same two lines.
        assert!(!world.shift_project(EntityId(1), false, harness::BUILTIN, false));
        assert!(!world.shift_project(EntityId(2), true, harness::BUILTIN, false));

        // With nothing above it but later ones, there is one line, the named one.
        world.replace(vec![
            put_away(1, "shelved"),
            project(3, "busy"),
            session(4, 3, "going", "running"),
        ]);
        let names: Vec<_> = labels(&world.tree(harness::BUILTIN, false))
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(names, ["busy", "going", "later", "shelved"]);
        // And with nothing but later ones, no line at all.
        world.replace(vec![put_away(1, "shelved")]);
        assert_eq!(labels(&world.tree(harness::BUILTIN, false)).len(), 1);
    }

    #[test]
    fn offline_every_session_is_disconnected() {
        let mut world = World::default();
        world.replace(vec![project(1, "p"), session(2, 1, "s", "running")]);
        let tree = world.tree(harness::BUILTIN, true);
        assert_eq!(tree.rows()[1].status, Some(harness::DISCONNECTED));
    }

    #[test]
    fn an_unknown_status_is_idle_rather_than_an_error() {
        let mut world = World::default();
        world.replace(vec![project(1, "p"), session(2, 1, "s", "who-knows")]);
        assert_eq!(
            world.tree(harness::BUILTIN, false).rows()[1].status,
            Some(harness::FRESH)
        );
    }

    // -- other machines (M3.21) ---------------------------------------------

    /// An entity from host 1, as its link delivers it.
    fn remote(entity: Entity) -> Entity {
        match crate::hosts::ids::tag_event(Event::Upserted(entity), 1) {
            Event::Upserted(e) => e,
            _ => unreachable!(),
        }
    }

    use wf_core::proto::Event;

    fn with_a_host() -> World {
        let mut world = World::default();
        world.set_hosts(&["box".to_string()]);
        world.set_host_link(1, Link::Up);
        world.replace(vec![project(1, "here"), session(2, 1, "local", "running")]);
        world.replace_host(
            1,
            vec![
                remote(project(1, "there")),
                remote(session(2, 1, "far", "running")),
            ],
        );
        world
    }

    #[test]
    fn each_daemon_s_snapshot_replaces_its_own_rows_and_no_others() {
        let mut world = with_a_host();
        let names = |w: &World| -> Vec<String> {
            labels(&w.tree(harness::BUILTIN, false))
                .into_iter()
                .map(|(_, l)| l)
                .collect()
        };
        assert_eq!(names(&world), ["here", "local", "there @box", "far"]);
        // This machine's daemon reconnecting says nothing about the host's.
        // Its project has no session now, so it sits below the line, and the
        // host's, still running, above it.
        world.replace(vec![project(1, "here")]);
        assert_eq!(names(&world), ["there @box", "far", "", "here"]);
    }

    #[test]
    fn a_host_that_stops_answering_greys_its_own_sessions_only() {
        let mut world = with_a_host();
        world.set_host_link(1, Link::Down("Connection timed out".into()));
        let tree = world.tree(harness::BUILTIN, false);
        let row = |name: &str| {
            tree.rows()
                .iter()
                .find(|r| r.label.starts_with(name))
                .cloned()
                .unwrap_or_else(|| panic!("no row {name}: {:?}", labels(&tree)))
        };
        assert_eq!(row("far").status, Some(harness::DISCONNECTED));
        assert_ne!(row("local").status, Some(harness::DISCONNECTED));
        assert_eq!(row("there").label, "there @box (unreachable)");
        // And this machine going offline greys only this machine's.
        world.set_host_link(1, Link::Up);
        let tree = world.tree(harness::BUILTIN, true);
        let far = tree.rows().iter().find(|r| r.label == "far").unwrap();
        assert_ne!(far.status, Some(harness::DISCONNECTED));
    }

    #[test]
    fn a_host_with_nothing_listed_has_a_row_saying_where_it_stands() {
        let mut world = World::default();
        world.set_hosts(&["box".to_string()]);
        world.replace(vec![project(1, "here")]);
        let names: Vec<String> = labels(&world.tree(harness::BUILTIN, false))
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(names, ["here", "@box (connecting)"]);
        world.set_host_link(1, Link::Down("no route".into()));
        let tree = world.tree(harness::BUILTIN, false);
        assert_eq!(tree.rows()[1].label, "@box (unreachable)");
        world.set_host_link(1, Link::OutOfDate("rebuild it".into()));
        let tree = world.tree(harness::BUILTIN, false);
        assert_eq!(tree.rows()[1].label, "@box (out of date)");
    }

    #[test]
    fn a_host_built_from_other_code_says_out_of_date_not_unreachable() {
        let mut world = with_a_host();
        world.set_host_link(1, Link::OutOfDate("box runs other code".into()));
        let tree = world.tree(harness::BUILTIN, false);
        let row = |name: &str| {
            tree.rows()
                .iter()
                .find(|r| r.label.starts_with(name))
                .cloned()
                .unwrap()
        };
        assert_eq!(row("there").label, "there @box (out of date)");
        // Nothing can be said to it, so its sessions grey as they would down.
        assert_eq!(row("far").status, Some(harness::DISCONNECTED));
    }

    // -- remembered rows and where a machine stands (M3.26) ----------------

    #[test]
    fn a_machine_s_remembered_rows_are_listed_but_not_trusted_until_it_answers() {
        let mut world = World::default();
        world.set_hosts(&["box".to_string()]);
        world.recall_host(
            1,
            Remembered {
                entities: vec![
                    remote(project(1, "there")),
                    remote(session(2, 1, "far", "running")),
                ],
                order: vec![tag(EntityId(1), 1)],
            },
        );
        let tree = world.tree(harness::BUILTIN, false);
        let far = tree.rows().iter().find(|r| r.label == "far").unwrap();
        assert_eq!(far.status, Some(harness::DISCONNECTED));
        assert!(
            tree.rows()
                .iter()
                .any(|r| r.label == "there @box (connecting)"),
            "{:?}",
            labels(&tree)
        );
        // Nothing to write down: these rows are what was written down.
        assert!(world.take_unsaved().is_empty());

        // Its own word replaces them, and is trusted.
        world.set_host_link(1, Link::Up);
        world.replace_host(
            1,
            vec![
                remote(project(1, "there")),
                remote(session(3, 1, "new", "running")),
            ],
        );
        let tree = world.tree(harness::BUILTIN, false);
        let names: Vec<String> = labels(&tree).into_iter().map(|(_, l)| l).collect();
        assert_eq!(names, ["there @box", "new"]);
        assert_ne!(tree.rows()[1].status, Some(harness::DISCONNECTED));
    }

    #[test]
    fn a_machine_that_answered_has_its_rows_handed_out_to_be_written_down() {
        let mut world = with_a_host();
        let kept = world.take_unsaved();
        assert_eq!(kept.len(), 1, "only the other machine, never this one");
        let (name, rows) = &kept[0];
        assert_eq!(name, "box");
        assert_eq!(rows.entities.len(), 2);
        assert_eq!(rows.order, [tag(EntityId(1), 1)]);
        assert!(world.take_unsaved().is_empty(), "handed out once");

        // A change to this machine's rows is not the other machine's news.
        world.upsert(session(3, 1, "local two", "running"));
        assert!(world.take_unsaved().is_empty());
        world.upsert(remote(session(4, 1, "far two", "running")));
        assert_eq!(world.take_unsaved()[0].1.entities.len(), 3);
        world.remove(tag(EntityId(4), 1));
        assert_eq!(world.take_unsaved()[0].1.entities.len(), 2);
    }

    #[test]
    fn remembered_rows_take_the_number_the_machine_has_now() {
        // Kept while the box was the first machine in the file...
        let mut first = with_a_host();
        let (_, rows) = first.take_unsaved().remove(0);
        // ...and recalled after another was put in front of it.
        let mut world = World::default();
        world.set_hosts(&["new".to_string(), "box".to_string()]);
        world.recall_host(2, rows);
        let there = tag(EntityId(1), 2);
        assert_eq!(world.project(there).map(|p| p.name.as_str()), Some("there"));
        assert_eq!(world.project_order(), [there]);
        assert!(world.contains(tag(EntityId(2), 2)));
        assert!(!world.contains(tag(EntityId(1), 1)));
    }

    #[test]
    fn a_machine_says_where_it_stands_in_words() {
        let mut world = World::default();
        world.set_hosts(&["box".to_string()]);
        let state = |w: &World| w.host(1).unwrap().state();
        assert_eq!(state(&world), HostState::Connecting);
        world.set_host_link(1, Link::Down("Connection timed out".into()));
        assert_eq!(
            state(&world),
            HostState::Unreachable,
            "never reached this run"
        );
        world.set_host_link(
            1,
            Link::Down("josh@box: Permission denied (publickey).".into()),
        );
        assert_eq!(state(&world), HostState::TurnedAway);
        world.set_host_link(1, Link::OutOfDate("rebuild it".into()));
        assert_eq!(state(&world), HostState::OutOfDate);
        world.set_host_link(1, Link::Up);
        assert_eq!(state(&world), HostState::Connecting, "up, but no word yet");
        world.replace_host(1, vec![]);
        assert_eq!(state(&world), HostState::Connected);
        world.set_host_link(1, Link::Down("Connection reset".into()));
        assert_eq!(state(&world), HostState::Reconnecting, "was up this run");
    }

    #[test]
    fn a_project_moves_only_among_its_own_machine_s() {
        let mut world = World::default();
        world.set_hosts(&["box".to_string()]);
        world.replace(vec![project(1, "a"), project(2, "b")]);
        world.replace_host(1, vec![remote(project(1, "c")), remote(project(2, "d"))]);
        let c = crate::hosts::ids::tag(EntityId(1), 1);
        let d = crate::hosts::ids::tag(EntityId(2), 1);
        // Up from the top of its own machine's projects goes nowhere, though
        // a project of this machine's is right above it.
        assert!(!world.shift_project(c, false, harness::BUILTIN, false));
        assert!(world.shift_project(d, false, harness::BUILTIN, false));
        assert_eq!(
            world.project_order(),
            [EntityId(1), EntityId(2), d, c],
            "this machine's first, then the host's in its new order"
        );
        // A local project added later still comes before the host's.
        world.upsert(project(3, "e"));
        assert_eq!(world.project_order()[2], EntityId(3));
    }
}
