//! The other machines, as the world keeps them (M3.21, M3.26): where each
//! one's connection stands, whether it has answered this run, and what to
//! remember of its rows for the next.

use wf_core::proto::{Entity, EntityId};

use super::World;
use crate::hosts::ids::{host_of, tag, HostNo, LOCAL};
use crate::model::tree::{NodeKind, TreeBuilder};
use crate::model::Link;

/// A machine other than this one whose projects are listed (M3.21): what the
/// list calls it, and where its connection stands.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct HostLine {
    pub name: String,
    pub link: Link,
    /// Whether this machine's daemon has given its own word on what exists
    /// since the app opened. Until it has, its rows are the ones remembered
    /// from the last time it answered (M3.26): worth showing, so switching to
    /// it never shows an empty slot, and not worth trusting, so its sessions
    /// are drawn disconnected.
    pub seen: bool,
}

impl HostLine {
    /// What the list says beside one of this machine's projects, when there
    /// is something to say: why its rows are not live.
    pub fn trouble(&self) -> Option<&'static str> {
        if self.link.is_down() {
            Some(self.link.mark())
        } else if !self.seen {
            Some("connecting")
        } else {
            None
        }
    }

    /// Where this machine stands, in a word or two, for its line under the
    /// list. Read from the link and from whether it has answered this run, so
    /// a machine that was up and dropped says it is reconnecting, and one
    /// that never came up says it is unreachable.
    pub fn state(&self) -> HostState {
        match &self.link {
            Link::Up if self.seen => HostState::Connected,
            Link::Connecting | Link::Up => HostState::Connecting,
            Link::OutOfDate(_) => HostState::OutOfDate,
            Link::Down(why) if refused(why) => HostState::TurnedAway,
            Link::Down(_) if self.seen => HostState::Reconnecting,
            Link::Down(_) => HostState::Unreachable,
        }
    }
}

/// Where another machine stands, as its line under the list says it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostState {
    Connecting,
    Connected,
    /// Was up this run, and is being tried again.
    Reconnecting,
    /// Has not been reached this run, and is being tried again.
    Unreachable,
    /// Answers, but was built from different code: a rebuild there fixes it.
    OutOfDate,
    /// Answers, and refused the key or the host's own key did not match:
    /// nothing on the network will fix it, so it is not called unreachable.
    TurnedAway,
}

impl HostState {
    pub fn words(self) -> &'static str {
        match self {
            HostState::Connecting => "connecting",
            HostState::Connected => "connected",
            HostState::Reconnecting => "reconnecting",
            HostState::Unreachable => "unreachable",
            HostState::OutOfDate => "out of date",
            HostState::TurnedAway => "turned away",
        }
    }
}

/// Whether ssh's last word says the machine answered and said no, rather than
/// not answering at all.
fn refused(why: &str) -> bool {
    [
        "Permission denied",
        "Host key verification failed",
        "Too many authentication failures",
        "REMOTE HOST IDENTIFICATION HAS CHANGED",
    ]
    .iter()
    .any(|said| why.contains(said))
}

/// One machine's rows, as they are kept on this one between runs.
#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct Remembered {
    pub entities: Vec<Entity>,
    /// Its projects, in its own daemon's order.
    pub order: Vec<EntityId>,
}

impl World {
    /// Name the other machines. Each starts out connecting.
    pub fn set_hosts(&mut self, names: &[String]) {
        self.hosts = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                (
                    crate::hosts::ids::host_number(i),
                    HostLine {
                        name: name.clone(),
                        link: Link::Connecting,
                        seen: false,
                    },
                )
            })
            .collect();
        self.regroup();
    }

    pub fn host(&self, host: HostNo) -> Option<&HostLine> {
        self.hosts.get(&host)
    }

    /// The other machines, in the file's order.
    pub fn hosts(&self) -> impl Iterator<Item = &HostLine> {
        self.hosts.values()
    }

    /// Put back what a machine had the last time it answered, until it
    /// answers again. Its rows are listed but not trusted: [`HostLine::seen`]
    /// stays false, so its sessions are drawn disconnected. The ids are
    /// tagged again for the number the machine has now, which is its place in
    /// the file and may have moved since they were kept.
    pub fn recall_host(&mut self, host: HostNo, kept: Remembered) {
        if self.hosts.get(&host).is_none_or(|h| h.seen) {
            return;
        }
        let entities = match crate::hosts::ids::tag_event(
            wf_core::proto::Event::Snapshot {
                entities: kept.entities,
            },
            host,
        ) {
            wf_core::proto::Event::Snapshot { entities } => entities,
            _ => unreachable!("a snapshot is tagged as a snapshot"),
        };
        let order: Vec<EntityId> = kept.order.into_iter().map(|id| tag(id, host)).collect();
        self.place(host, entities);
        self.set_project_order(&order);
        self.unsaved.remove(&host);
    }

    /// The machines whose rows changed since this was last asked, each with
    /// what to remember for it, under its name.
    pub fn take_unsaved(&mut self) -> Vec<(String, Remembered)> {
        let hosts = std::mem::take(&mut self.unsaved);
        hosts
            .into_iter()
            .filter_map(|host| {
                let line = self.hosts.get(&host).filter(|h| h.seen)?;
                let ours = |id: &EntityId| host_of(id.0) == host;
                Some((
                    line.name.clone(),
                    Remembered {
                        entities: self
                            .entities
                            .iter()
                            .filter(|(id, _)| ours(id))
                            .map(|(_, e)| e.clone())
                            .collect(),
                        order: self.order.iter().copied().filter(ours).collect(),
                    },
                ))
            })
            .collect()
    }

    /// Note that a machine's rows changed, if it is another machine.
    pub(super) fn touched(&mut self, id: EntityId) {
        let host = host_of(id.0);
        if host != LOCAL && self.hosts.contains_key(&host) {
            self.unsaved.insert(host);
        }
    }

    /// The other machines' names, in the file's order.
    pub fn host_names(&self) -> Vec<String> {
        self.hosts.values().map(|h| h.name.clone()).collect()
    }

    pub fn set_host_link(&mut self, host: HostNo, link: Link) {
        if let Some(line) = self.hosts.get_mut(&host) {
            line.link = link;
        }
    }

    /// The other machines with no projects in the list: one that has not
    /// answered since the app opened, or answered with none.
    pub(super) fn hosts_without_projects(&self) -> Vec<(HostNo, &HostLine)> {
        self.hosts
            .iter()
            .filter(|(host, _)| !self.order.iter().any(|id| host_of(id.0) == **host))
            .map(|(host, line)| (*host, line))
            .collect()
    }

    /// A row for such a machine, so it is never simply missing from the list.
    /// It says where its connection stands, and sits below the first line.
    pub(super) fn placeholder(b: &mut TreeBuilder, host: HostNo, line: &HostLine) {
        let label = format!("@{} ({})", line.name, line.link.mark());
        b.keyed(
            tag(EntityId(0), host).0,
            None,
            NodeKind::Project,
            &label,
            None,
        );
    }
}
