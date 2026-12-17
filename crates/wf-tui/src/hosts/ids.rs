//! Two daemons' ids in one list.
//!
//! Each daemon counts its ids up from 1, so the local one and a remote one
//! will both have a project 1. The app keys everything it remembers — folds,
//! the selection, the pane — by id, so the ids from a remote daemon get that
//! host's number in their top byte on the way in, and lose it on the way out.
//! **Local ids are never touched**: their top byte is 0 already, and a counter
//! that started at 1 does not reach 2^56.
//!
//! Both directions are exhaustive matches over the wire types, so a message
//! added to the protocol does not compile until somebody has said which of its
//! fields are ids — the same reason [`wf_core::proto::Request::keep`] is.

use wf_core::proto::{Entity, EntityId, Event, Request};

/// Which machine an id belongs to: 0 is this one, 1 the first host in the
/// file, and so on.
pub type HostNo = u8;

/// This machine.
pub const LOCAL: HostNo = 0;

const SHIFT: u32 = 56;
const LOW: u64 = (1 << SHIFT) - 1;

/// The number of the host at `index` in the file.
pub fn host_number(index: usize) -> HostNo {
    HostNo::try_from(index + 1).expect("the file is checked for how many hosts it names")
}

/// Which host an id came from.
pub fn host_of(id: u64) -> HostNo {
    (id >> SHIFT) as HostNo
}

/// An id from `host`'s daemon, as the app keys it.
pub fn tag(id: EntityId, host: HostNo) -> EntityId {
    EntityId((id.0 & LOW) | (u64::from(host) << SHIFT))
}

/// An id as its own daemon knows it.
pub fn untag(id: EntityId) -> EntityId {
    EntityId(id.0 & LOW)
}

fn tag_entity(entity: Entity, host: HostNo) -> Entity {
    match entity {
        Entity::Project(mut p) => {
            p.id = tag(p.id, host);
            Entity::Project(p)
        }
        Entity::Worktree(mut w) => {
            w.id = tag(w.id, host);
            w.project = tag(w.project, host);
            Entity::Worktree(w)
        }
        Entity::Session(mut s) => {
            s.id = tag(s.id, host);
            s.parent = tag(s.parent, host);
            Entity::Session(s)
        }
    }
}

/// An event from `host`'s daemon, with every id in it made the app's.
pub fn tag_event(event: Event, host: HostNo) -> Event {
    let t = |id| tag(id, host);
    match event {
        // The record of working time names no entity: it is kept by name and
        // folder so it outlives the rows.
        Event::Welcome { .. }
        | Event::Incompatible { .. }
        | Event::Error { .. }
        | Event::Time(_)
        | Event::Today(_)
        // Names machines, and an id only its own daemon reads.
        | Event::Carried(_)
        | Event::Kept(_) => event,
        Event::Snapshot { entities } => Event::Snapshot {
            entities: entities.into_iter().map(|e| tag_entity(e, host)).collect(),
        },
        Event::Upserted(entity) => Event::Upserted(tag_entity(entity, host)),
        Event::Removed(id) => Event::Removed(t(id)),
        Event::Screen(mut frame) => {
            frame.session = t(frame.session);
            Event::Screen(frame)
        }
        Event::History {
            session,
            epoch,
            from,
            lines,
        } => Event::History {
            session: t(session),
            epoch,
            from,
            lines,
        },
        Event::Started { session } => Event::Started {
            session: t(session),
        },
        Event::Added { project } => Event::Added {
            project: t(project),
        },
        Event::Moved { project } => Event::Moved {
            project: t(project),
        },
        Event::Ordered { projects } => Event::Ordered {
            projects: projects.into_iter().map(t).collect(),
        },
        Event::Archived {
            project,
            conversations,
        } => Event::Archived {
            project: t(project),
            conversations,
        },
        Event::Exited { session, code } => Event::Exited {
            session: t(session),
            code,
        },
    }
}

/// Which host a request is for, by the ids in it, and the request as that
/// host's daemon knows it. `None` for the requests that carry no id; the
/// router decides those for itself.
pub fn untag_request(req: Request) -> (Option<HostNo>, Request) {
    let h = |id: EntityId| Some(host_of(id.0));
    match req {
        Request::Hello { .. }
        | Request::Subscribe
        | Request::AddProject { .. }
        | Request::OrderProjects { .. }
        | Request::Time { .. }
        // This machine's daemon moves sessions, whichever machine they are on.
        | Request::Carry(_)
        | Request::WhereKept { .. }
        | Request::Shutdown => (None, req),
        Request::Attach {
            session,
            cols,
            rows,
        } => (
            h(session),
            Request::Attach {
                session: untag(session),
                cols,
                rows,
            },
        ),
        Request::Detach { session } => (
            h(session),
            Request::Detach {
                session: untag(session),
            },
        ),
        Request::Input { session, data } => (
            h(session),
            Request::Input {
                session: untag(session),
                data,
            },
        ),
        Request::Resize {
            session,
            cols,
            rows,
        } => (
            h(session),
            Request::Resize {
                session: untag(session),
                cols,
                rows,
            },
        ),
        Request::History {
            session,
            from,
            count,
        } => (
            h(session),
            Request::History {
                session: untag(session),
                from,
                count,
            },
        ),
        Request::Start {
            parent,
            branch,
            prompt,
        } => (
            h(parent),
            Request::Start {
                parent: untag(parent),
                branch,
                prompt,
            },
        ),
        Request::Prompt { session, text } => (
            h(session),
            Request::Prompt {
                session: untag(session),
                text,
            },
        ),
        Request::StartAgain { session } => (
            h(session),
            Request::StartAgain {
                session: untag(session),
            },
        ),
        Request::Archive { session } => (
            h(session),
            Request::Archive {
                session: untag(session),
            },
        ),
        Request::ArchiveAnyway { session } => (
            h(session),
            Request::ArchiveAnyway {
                session: untag(session),
            },
        ),
        Request::ListArchived { project } => (
            h(project),
            Request::ListArchived {
                project: untag(project),
            },
        ),
        Request::Unarchive { project, id } => (
            h(project),
            Request::Unarchive {
                project: untag(project),
                id,
            },
        ),
        Request::SetWaiting { session, on } => (
            h(session),
            Request::SetWaiting {
                session: untag(session),
                on,
            },
        ),
        Request::SetMuted { target, on } => (
            h(target),
            Request::SetMuted {
                target: untag(target),
                on,
            },
        ),
        Request::Reclaim { worktree } => (
            h(worktree),
            Request::Reclaim {
                worktree: untag(worktree),
            },
        ),
        Request::Forget { project, put_away } => (
            h(project),
            Request::Forget {
                project: untag(project),
                put_away,
            },
        ),
        Request::MoveProject { project, to } => (
            h(project),
            Request::MoveProject {
                project: untag(project),
                to,
            },
        ),
        Request::SetIsolated { project, on } => (
            h(project),
            Request::SetIsolated {
                project: untag(project),
                on,
            },
        ),
        Request::SetLater { project, on } => (
            h(project),
            Request::SetLater {
                project: untag(project),
                on,
            },
        ),
        Request::SetArchived { project, on } => (
            h(project),
            Request::SetArchived {
                project: untag(project),
                on,
            },
        ),
        Request::SetPriority { project, on } => (
            h(project),
            Request::SetPriority {
                project: untag(project),
                on,
            },
        ),
        Request::SetElsewhere { project, on } => (
            h(project),
            Request::SetElsewhere {
                project: untag(project),
                on,
            },
        ),
        Request::SetAccount { project, account } => (
            h(project),
            Request::SetAccount {
                project: untag(project),
                account,
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wf_core::proto::{Project, Session};

    #[test]
    fn a_local_id_is_its_own_tag_and_a_remote_one_round_trips() {
        assert_eq!(tag(EntityId(7), LOCAL), EntityId(7));
        let remote = tag(EntityId(7), 3);
        assert_ne!(remote, EntityId(7));
        assert_eq!(host_of(remote.0), 3);
        assert_eq!(untag(remote), EntityId(7));
        assert_eq!(host_of(7), LOCAL);
    }

    #[test]
    fn every_id_in_a_snapshot_is_tagged() {
        let snapshot = Event::Snapshot {
            entities: vec![
                Entity::Project(Project {
                    id: EntityId(1),
                    name: "p".into(),
                    path: "/home/josh/p".into(),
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
                }),
                Entity::Session(Session {
                    id: EntityId(2),
                    parent: EntityId(1),
                    name: "s".into(),
                    status: "fresh".into(),
                    permission_mode: None,
                    model: None,
                    updated: 0,
                    waiting: false,
                    muted: false,
                }),
            ],
        };
        let Event::Snapshot { entities } = tag_event(snapshot, 1) else {
            unreachable!()
        };
        for e in &entities {
            assert_eq!(host_of(e.id().0), 1, "{e:?}");
        }
        let Entity::Session(s) = &entities[1] else {
            unreachable!()
        };
        assert_eq!(s.parent, tag(EntityId(1), 1));
    }

    #[test]
    fn a_request_says_which_host_it_is_for_and_leaves_without_the_tag() {
        let (host, req) = untag_request(Request::Archive {
            session: tag(EntityId(9), 2),
        });
        assert_eq!(host, Some(2));
        assert_eq!(
            req,
            Request::Archive {
                session: EntityId(9)
            }
        );
        let (host, _) = untag_request(Request::Subscribe);
        assert_eq!(host, None);
    }
}
