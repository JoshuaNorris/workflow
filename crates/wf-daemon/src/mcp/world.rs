//! Every machine's projects at once, and which of them are one: what a name in
//! a tool call is looked up in.

use wf_core::links::{self, Copy, Links, Place};
use wf_core::proto::{EntityId, Project};

use super::machines::Talk;

/// A project, by the machine it is on (a place in [`World::talks`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct At {
    pub talk: usize,
    pub id: EntityId,
}

pub struct World {
    pub talks: Vec<Talk>,
    /// Machines that did not answer, each with why.
    pub missed: Vec<String>,
    groups: Vec<Vec<At>>,
}

impl World {
    /// This machine's connection comes first in `talks`, when it is there.
    pub fn new(talks: Vec<Talk>, missed: Vec<String>, links: &Links) -> World {
        let mut world = World {
            talks,
            missed,
            groups: Vec::new(),
        };
        world.regroup(links);
        world
    }

    /// Work out again which projects are copies of one.
    pub fn regroup(&mut self, links: &Links) {
        let all = self.all();
        let copies: Vec<Copy> = all
            .iter()
            .map(|at| Copy {
                place: self.place(*at),
                home: self.project(*at).home.clone(),
            })
            .collect();
        self.groups = links::group(&copies, links)
            .into_iter()
            .map(|group| group.into_iter().map(|i| all[i]).collect())
            .collect();
    }

    pub fn all(&self) -> Vec<At> {
        let each = self.talks.iter().enumerate();
        each.flat_map(|(talk, t)| t.projects().map(move |p| At { talk, id: p.id }))
            .collect()
    }

    /// Every copy of this project, the one it is listed as first.
    pub fn copies(&self, at: At) -> Vec<At> {
        let group = self.groups.iter().find(|g| g.contains(&at));
        group.cloned().unwrap_or_else(|| vec![at])
    }

    pub fn project(&self, at: At) -> &Project {
        let mut projects = self.talks[at.talk].projects();
        projects
            .find(|p| p.id == at.id)
            .expect("a project just listed")
    }

    pub fn place(&self, at: At) -> Place {
        let p = self.project(at);
        Place {
            machine: self.talks[at.talk].machine.clone(),
            path: p.path.clone(),
            agent: p.agent.clone(),
        }
    }

    pub fn name(&self, at: At) -> String {
        self.talks[at.talk].name(at.id)
    }

    /// Which project is meant: a reference, a name or a folder. A name several
    /// copies of one project share means that project.
    pub fn find(&self, said: &str) -> Result<At, String> {
        let said = said.trim();
        let all = self.all();
        if let Some(at) = all
            .iter()
            .find(|at| self.name(**at).eq_ignore_ascii_case(said))
        {
            return Ok(*at);
        }
        let found: Vec<At> = all
            .into_iter()
            .filter(|at| {
                let p = self.project(*at);
                p.name.eq_ignore_ascii_case(said)
                    || crate::projects::same_path(&p.path, std::path::Path::new(said))
            })
            .collect();
        let missed = match self.missed.as_slice() {
            [] => String::new(),
            why => format!(" ({})", why.join("; ")),
        };
        let Some(first) = found.first() else {
            return Err(format!("there is no project called {said}{missed}"));
        };
        let copies = self.copies(*first);
        if found.iter().all(|at| copies.contains(at)) {
            return Ok(copies[0]);
        }
        Err(format!(
            "{said} could be any of these; say which by its reference: {}",
            self.listed(&found)
        ))
    }

    /// The same, for something done to one copy and not to all of them.
    pub fn find_copy(&self, said: &str) -> Result<At, String> {
        let at = self.find(said)?;
        let copies = self.copies(at);
        if copies.len() > 1 && !self.name(at).eq_ignore_ascii_case(said.trim()) {
            return Err(format!(
                "{said} is on several machines, and this is done to one copy; say which by its \
                 reference: {}",
                self.listed(&copies)
            ));
        }
        Ok(at)
    }

    fn listed(&self, all: &[At]) -> String {
        let each = all
            .iter()
            .map(|at| format!("{} ({})", self.name(*at), self.project(*at).path));
        each.collect::<Vec<_>>().join(", ")
    }
}
