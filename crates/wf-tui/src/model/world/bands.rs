//! Which groups of the list a project is in, and moving it within one.
//!
//! The sessions decide: what is going is above the line and what is waiting is
//! below it, so a project with both is listed twice (M3.34).

use wf_core::proto::EntityId;

use super::World;
use crate::harness::Harness;
use crate::hosts::ids::host_of;

/// The groups the projects are listed in, top to bottom. A project with both
/// kinds of session is in two of them: see [`World::bands`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Band {
    /// Something going in it. Lists the sessions that are not waiting.
    Running,
    /// Not put away. Lists the waiting sessions, if there are any.
    Current,
    /// Put away for later. Lists the waiting sessions, if there are any.
    Later,
    /// Archived: in the folder at the very bottom, whatever it has.
    Archived,
}

impl World {
    /// Move a project one place up or down the list. False at either end, or
    /// for something that is not a project.
    ///
    /// "Place" means among the projects between the same two lines: the next
    /// one in the same group. Swapping with a neighbour across a line would
    /// change nothing anyone can see, because the sessions and the later mark
    /// decide the group. A project listed twice moves in the group it was
    /// picked up in: `below` says it was the listing under the line.
    pub fn shift_project(
        &mut self,
        id: EntityId,
        below: bool,
        down: bool,
        harness: &'static dyn Harness,
        offline: bool,
    ) -> bool {
        let Some(at) = self.order.iter().position(|p| *p == id) else {
            return false;
        };
        let bands = self.bands(id, harness, offline);
        let band = if below { bands.last() } else { bands.first() };
        let Some(&band) = band else {
            return false;
        };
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
                && self.bands(other, harness, offline).contains(&band)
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

    /// Which groups a project is listed in, top to bottom: never none, and two
    /// when it has both something going and something waiting (M3.34).
    ///
    /// What is going is listed at the top, whatever the later mark says; what
    /// is waiting is listed where the project sits with nothing going, and so
    /// is a project with no sessions at all. Nothing outranks the archive —
    /// starting a session takes a project out of it, and what is left running
    /// in one is a conversation open in another window, which is not a reason
    /// to list it.
    pub fn bands(
        &self,
        project: EntityId,
        harness: &'static dyn Harness,
        offline: bool,
    ) -> Vec<Band> {
        if self.is_archived(project, offline) {
            return vec![Band::Archived];
        }
        let copies = self.copies(project);
        // Any copy's sessions: a linked project is running when any machine
        // has something going in it.
        let (mut going, mut waiting) = (false, false);
        for s in self.sessions_of(&copies) {
            if self.status_of(harness, s, offline) == crate::harness::WAITING {
                waiting = true;
            } else {
                going = true;
            }
        }
        let mut bands = Vec::with_capacity(2);
        if going {
            bands.push(Band::Running);
        }
        if waiting || !going {
            bands.push(if self.project(project).is_some_and(|p| p.later) {
                Band::Later
            } else {
                Band::Current
            });
        }
        bands
    }

    /// Whether a project is in the archive: every copy of it is, since starting
    /// a task in one copy takes that copy out, and the entry with it (M3.27).
    ///
    /// A copy on a machine that is not answering, with nothing in it, has no
    /// say while another copy does: it cannot be told, so a sleeping machine
    /// would otherwise keep the project out of the archive for as long as it
    /// slept.
    pub fn is_archived(&self, project: EntityId, offline: bool) -> bool {
        let copies = self.copies(project);
        let archived = |c: &EntityId| self.project(*c).is_some_and(|p| p.archived);
        let no_say = |c: &EntityId| {
            self.unreachable(*c, offline) && self.sessions_of(&[*c]).next().is_none()
        };
        copies.iter().any(archived) && copies.iter().all(|c| archived(c) || no_say(c))
    }
}
