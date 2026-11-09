//! Which connection a request goes down.
//!
//! The app has one outbox and does not know there is more than one daemon;
//! this is that outbox when there is. A request about an entity goes to the
//! daemon whose id it is, without the host's tag. The few that name no entity
//! are decided here:
//!
//! * `AddProject` goes to the host its path is typed after
//!   (`merger-box:/home/josh/thing`), and to this machine otherwise.
//! * `OrderProjects` is split: each daemon hears the order of its own
//!   projects, which is the only order it can keep.
//! * Everything else that names nothing is this machine's.
//!
//! **One more thing a single daemon did for free.** A connection shows one
//! session's screen, and attaching another detaches the first — within that
//! connection. A pane moving from a session on one machine to a session on
//! another would leave the first machine sending screens nobody is looking at,
//! over ssh, for as long as the app runs. So an attach on a different host
//! than the last one detaches the last one first.

use wf_core::proto::{EntityId, Request};

use super::ids::{self, HostNo, LOCAL};
use crate::link::Outbox;

pub struct Router {
    /// This machine's link first, then each host's in the file's order: the
    /// index is the host's number.
    links: Vec<Box<dyn Outbox>>,
    /// The hosts' names, for reading a typed path.
    names: Vec<String>,
    /// The pane's session as the app keys it, while one is attached.
    attached: Option<EntityId>,
}

impl Router {
    pub fn new(local: Box<dyn Outbox>, remotes: Vec<(String, Box<dyn Outbox>)>) -> Router {
        let mut links = vec![local];
        let mut names = Vec::new();
        for (name, link) in remotes {
            names.push(name);
            links.push(link);
        }
        Router {
            links,
            names,
            attached: None,
        }
    }

    fn to(&mut self, host: HostNo, req: Request) {
        // An id with a host nobody configured did not come from any of these
        // links, so there is nobody to tell.
        if let Some(link) = self.links.get_mut(usize::from(host)) {
            link.send(req);
        }
    }
}

impl Outbox for Router {
    fn send(&mut self, req: Request) {
        match req {
            Request::AddProject { path, agent } => match super::split_path(&self.names, &path) {
                Some((host, there)) => self.to(
                    host,
                    Request::AddProject {
                        path: there.to_string(),
                        agent,
                    },
                ),
                None => self.to(LOCAL, Request::AddProject { path, agent }),
            },
            Request::OrderProjects { order } => {
                let mut per: Vec<Vec<EntityId>> = vec![Vec::new(); self.links.len()];
                for id in order {
                    if let Some(list) = per.get_mut(usize::from(ids::host_of(id.0))) {
                        list.push(ids::untag(id));
                    }
                }
                for (host, order) in per.into_iter().enumerate() {
                    if !order.is_empty() {
                        let host = HostNo::try_from(host).expect("at most MAX_HOSTS links");
                        self.to(host, Request::OrderProjects { order });
                    }
                }
            }
            req => {
                let keyed = match &req {
                    Request::Attach { session, .. } => Some((*session, true)),
                    Request::Detach { session } => Some((*session, false)),
                    _ => None,
                };
                if let Some((session, attaching)) = keyed {
                    let host = ids::host_of(session.0);
                    match self.attached {
                        Some(before) if attaching && ids::host_of(before.0) != host => {
                            self.to(
                                ids::host_of(before.0),
                                Request::Detach {
                                    session: ids::untag(before),
                                },
                            );
                        }
                        _ => {}
                    }
                    self.attached = if attaching {
                        Some(session)
                    } else if self.attached == Some(session) {
                        None
                    } else {
                        self.attached
                    };
                }
                let (host, req) = ids::untag_request(req);
                self.to(host.unwrap_or(LOCAL), req);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use crate::hosts::ids::tag;

    #[derive(Clone, Default)]
    struct Heard(Arc<Mutex<Vec<Request>>>);

    impl Outbox for Heard {
        fn send(&mut self, req: Request) {
            self.0.lock().unwrap().push(req);
        }
    }

    impl Heard {
        fn take(&self) -> Vec<Request> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    fn router() -> (Router, Heard, Heard) {
        let local = Heard::default();
        let remote = Heard::default();
        let router = Router::new(
            Box::new(local.clone()),
            vec![(
                "box".to_string(),
                Box::new(remote.clone()) as Box<dyn Outbox>,
            )],
        );
        (router, local, remote)
    }

    #[test]
    fn a_request_goes_to_the_host_that_owns_its_id() {
        let (mut r, local, remote) = router();
        r.send(Request::Archive {
            session: EntityId(4),
        });
        r.send(Request::Archive {
            session: tag(EntityId(4), 1),
        });
        assert_eq!(
            local.take(),
            [Request::Archive {
                session: EntityId(4)
            }]
        );
        assert_eq!(
            remote.take(),
            [Request::Archive {
                session: EntityId(4)
            }]
        );
    }

    #[test]
    fn a_folder_typed_after_a_host_is_added_there() {
        let (mut r, local, remote) = router();
        r.send(Request::AddProject {
            path: "box:/home/josh/app".into(),
            agent: "hanz".into(),
        });
        r.send(Request::AddProject {
            path: r"C:\code\app".into(),
            agent: String::new(),
        });
        assert_eq!(
            remote.take(),
            [Request::AddProject {
                path: "/home/josh/app".into(),
                agent: "hanz".into(),
            }]
        );
        assert_eq!(
            local.take(),
            [Request::AddProject {
                path: r"C:\code\app".into(),
                agent: String::new(),
            }]
        );
    }

    #[test]
    fn the_order_is_split_between_the_hosts() {
        let (mut r, local, remote) = router();
        r.send(Request::OrderProjects {
            order: vec![EntityId(2), tag(EntityId(5), 1), EntityId(1)],
        });
        assert_eq!(
            local.take(),
            [Request::OrderProjects {
                order: vec![EntityId(2), EntityId(1)]
            }]
        );
        assert_eq!(
            remote.take(),
            [Request::OrderProjects {
                order: vec![EntityId(5)]
            }]
        );
    }

    #[test]
    fn moving_the_pane_to_another_host_detaches_it_from_the_first() {
        let (mut r, local, remote) = router();
        let attach = |session| Request::Attach {
            session,
            cols: 80,
            rows: 24,
        };
        r.send(attach(EntityId(3)));
        r.send(attach(EntityId(4)));
        assert_eq!(local.take().len(), 2, "on one host the daemon detaches");
        r.send(attach(tag(EntityId(3), 1)));
        assert_eq!(
            local.take(),
            [Request::Detach {
                session: EntityId(4)
            }]
        );
        assert_eq!(remote.take(), [attach(EntityId(3))]);
        // And back: the remote one is let go of.
        r.send(attach(EntityId(4)));
        assert_eq!(
            remote.take(),
            [Request::Detach {
                session: EntityId(3)
            }]
        );
    }
}
