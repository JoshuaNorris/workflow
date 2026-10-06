//! Putting a conversation away, and noticing that one has been.
//!
//! Two ways in, one result. **The person archives from the row**
//! ([`Daemon::archive`]): the row goes at once, whatever is running the
//! conversation is ended, and the transcript moves out of the folder
//! `claude --resume` lists. **Something else archives it** — the
//! `archive-session` skill in a terminal — and the scan in
//! [`crate::conversations`] sees the transcript gone and takes the row with it
//! ([`Daemon::drop_archived`]).

use wf_agent::conversations;
use wf_core::proto::{Entity, EntityId};
use wf_core::status;

use crate::daemon::Daemon;

impl Daemon {
    /// **Put a conversation away, from the row.**
    ///
    /// The row goes first, so the person sees it go; what is behind it follows:
    /// whatever is running the conversation is ended (the CLI would write the
    /// transcript again at the path it was moved from), and then the transcript
    /// moves out of the folder `--resume` lists. A conversation open in another
    /// window is refused, because it is not ours to end.
    ///
    /// **If the move fails the conversation comes back by itself:** its
    /// transcript is still in the folder, so the next look lists it again, and
    /// the error says why.
    pub fn archive(&self, session: EntityId) -> std::io::Result<()> {
        if self.is_elsewhere(session) {
            return Err(std::io::Error::other(
                "that conversation is open in another window; close it there first",
            ));
        }
        self.archive_anyway(session)
    }

    /// **Put a conversation away without asking whether it is open elsewhere.**
    ///
    /// The mark can be wrong, and then the row is one nothing else will remove.
    /// The person is asked first; this is what their yes does. If something
    /// really does have it open, the transcript it writes back stays hidden
    /// for as long as it lives.
    pub fn archive_anyway(&self, session: EntityId) -> std::io::Result<()> {
        let other = |what: &str| std::io::Error::other(what.to_string());
        let project = self
            .with_world(|entities| {
                let parent = entities.iter().find_map(|e| match e {
                    Entity::Session(s) if s.id == session => Some(s.parent),
                    _ => None,
                })?;
                entities.iter().find_map(|e| match e {
                    Entity::Project(p) if p.id == parent => Some(p.clone()),
                    Entity::Worktree(w) if w.id == parent => {
                        entities.iter().find_map(|e| match e {
                            Entity::Project(p) if p.id == w.project => Some(p.clone()),
                            _ => None,
                        })
                    }
                    _ => None,
                })
            })
            .ok_or_else(|| other("that session is no longer in the list"))?;
        let uuid = self
            .past_of(session)
            .map(|p| p.uuid)
            .or_else(|| {
                self.agents
                    .lock()
                    .expect("agents lock")
                    .get(&session)
                    .map(|a| a.uuid.clone())
            })
            .ok_or_else(|| other("that is not a conversation, so there is nothing to archive"))?;

        self.archiving
            .lock()
            .expect("archiving lock")
            .insert(uuid.clone());
        self.remove_entity(session);
        // Ends it if it is running, and waits for it to have gone.
        self.end_sessions(&[session]);

        let registry = self.registry();
        let moved = match self
            .config_dir_of(&project, registry.as_ref())
            .or_else(conversations::config_dir)
        {
            Some(dir) => conversations::archive_in(&dir, &project.path, &uuid),
            None => Ok(false),
        };
        self.archiving.lock().expect("archiving lock").remove(&uuid);
        self.on_disk.lock().expect("on-disk lock").remove(&uuid);
        moved.map(|_| ()).map_err(|e| {
            other(&format!(
                "could not archive that conversation ({e}); it is back in the list"
            ))
        })
    }

    /// **A finished session whose conversation has been archived goes with it.**
    ///
    /// A saved conversation's row is dropped by the scan the moment its
    /// transcript leaves the folder. A session this daemon started is a row of
    /// a different kind — it has a process, and a last screen — and nothing
    /// ever told it that the conversation behind it had been put away, so it
    /// sat there as "stopped" for good. The archive tool will not move a live
    /// conversation, only queue it for when it exits, so by the time the file
    /// is gone the session has ended: that is the one case taken here.
    ///
    /// **Only one that had a transcript and no longer does.** A task that died
    /// before saving anything keeps its row, because its last screen is the
    /// only record of why.
    pub(crate) fn drop_archived(
        &self,
        project: EntityId,
        owned: &[(EntityId, String)],
        found: &[conversations::Found],
    ) {
        {
            let mut seen = self.on_disk.lock().expect("on-disk lock");
            seen.extend(found.iter().map(|f| f.id.clone()));
        }
        for (id, uuid) in owned {
            if found.iter().any(|f| &f.id == uuid) {
                continue;
            }
            let had_one = self.on_disk.lock().expect("on-disk lock").contains(uuid);
            if had_one && self.is_finished_under(*id, project) {
                self.end_sessions(&[*id]);
                self.on_disk.lock().expect("on-disk lock").remove(uuid);
            }
        }
    }

    /// Whether this session has ended and sits under this project, directly or
    /// in one of its checkouts.
    fn is_finished_under(&self, session: EntityId, project: EntityId) -> bool {
        self.with_world(|entities| {
            let Some(row) = entities.iter().find_map(|e| match e {
                Entity::Session(s) if s.id == session => Some(s),
                _ => None,
            }) else {
                return false;
            };
            let under = row.parent == project
                || entities.iter().any(
                    |e| matches!(e, Entity::Worktree(w) if w.id == row.parent && w.project == project),
                );
            under && row.status == status::TERMINATED
        })
    }
}
