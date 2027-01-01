//! Putting a conversation away, and noticing that one has been.
//!
//! Two ways in, one result. **The person archives from the row**
//! ([`Daemon::archive`]): the row goes at once, whatever is running the
//! conversation is ended, and the transcript moves out of the folder
//! `claude --resume` lists — though any app it opened, a browser or an IDE,
//! is left running. **Something else archives it** — the
//! `archive-session` skill in a terminal — and the scan in
//! [`crate::conversations`] sees the transcript gone and takes the row with it
//! ([`Daemon::drop_archived`]).

use wf_agent::conversations;
use wf_core::proto::{Archived, Entity, EntityId, Project};
use wf_core::status;

use crate::daemon::Daemon;

/// How many put-away conversations a project offers back: the recent ones. A
/// longer list is a worse one to choose from, and the older ones stay put away.
const SHELF: usize = 20;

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
        let uuid = self.past_of(session).map(|p| p.uuid).or_else(|| {
            self.agents
                .lock()
                .expect("agents lock")
                .get(&session)
                .map(|a| a.uuid.clone())
        });
        let Some(uuid) = uuid else {
            // Ended, with no conversation of its own: most often a session that
            // was picked up again, whose conversation belongs to the newer row.
            // There is no transcript to move, but the row still has to be one
            // the person can clear, and nothing else would ever take it.
            if self.is_finished_under(session, project.id) {
                self.end_sessions(&[session]);
                return Ok(());
            }
            return Err(other(
                "that is not a conversation, so there is nothing to archive",
            ));
        };

        self.archiving
            .lock()
            .expect("archiving lock")
            .insert(uuid.clone());
        self.remove_entity(session);
        self.forget_waiting(&uuid);
        self.forget_muted(&uuid);
        // Ends it if it is running, and waits for it to have gone. The apps it
        // opened are left running: it is the conversation being put away.
        self.end_sessions_keeping_apps(&[session]);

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

    /// **Archive a project, or bring it back.**
    ///
    /// Archiving moves the project into the folder at the bottom of the list
    /// and puts every conversation in it away, the way Backspace does one:
    /// whatever is running them is ended first. A conversation open in another
    /// window is left alone, because it is not ours to end, and so is a session
    /// that never saved a conversation — there is nothing to put away, and its
    /// last screen is the only record of why.
    ///
    /// Bringing it back only moves the project. Its conversations stay put
    /// away, to be picked out one at a time like any other.
    ///
    /// **Every conversation is tried**, and one that would not move does not
    /// stop the rest: the error says how many, and why the first one did not.
    pub fn archive_project(&self, project: EntityId, on: bool) -> std::io::Result<()> {
        if !self.set_archived(project, on) {
            return Err(std::io::Error::other(
                "that project is no longer in the list",
            ));
        }
        if !on {
            return Ok(());
        }
        let sessions = self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Session(s) => Some((s.id, s.parent)),
                    _ => None,
                })
                .filter(|(_, parent)| {
                    *parent == project
                        || entities.iter().any(|e| {
                            matches!(e, Entity::Worktree(w) if w.id == *parent && w.project == project)
                        })
                })
                .map(|(id, _)| id)
                .collect::<Vec<_>>()
        });
        let mut failed = Vec::new();
        for session in sessions {
            if self.is_elsewhere(session) || !self.has_conversation(session) {
                continue;
            }
            if let Err(e) = self.archive_anyway(session) {
                failed.push(e);
            }
        }
        match failed.first() {
            None => Ok(()),
            Some(first) => Err(std::io::Error::other(format!(
                "the project is archived, but {} of its conversations could not be put away                  ({first})",
                failed.len()
            ))),
        }
    }

    /// Whether there is a conversation behind this session to put away: one
    /// found on the disk, or one this daemon started.
    fn has_conversation(&self, session: EntityId) -> bool {
        self.past_of(session).is_some()
            || self
                .agents
                .lock()
                .expect("agents lock")
                .contains_key(&session)
    }

    /// **The conversations put away for a project**, most recently written
    /// first. Read off the disk each time it is asked, because the archive tool
    /// in a terminal adds to it without telling anyone.
    pub fn archived(&self, project: EntityId) -> Vec<Archived> {
        let Some((row, dir)) = self.shelf_of(project) else {
            return Vec::new();
        };
        conversations::archived_in(&dir, &row.path, &row.agent, SHELF)
            .into_iter()
            .map(|s| Archived {
                id: s.id,
                title: s.title,
                updated: s.updated,
            })
            .collect()
    }

    /// **Bring a put-away conversation back**, as a row of its project at once
    /// rather than at the next look at the disk.
    ///
    /// The id may be one this daemon hid because a process still had it open
    /// when it was put away; it is no longer to be hidden, since the person
    /// has now asked for it by name.
    ///
    /// An archived project comes out of the archive with it.
    pub fn unarchive(&self, project: EntityId, id: &str) -> std::io::Result<()> {
        let other = |what: &str| std::io::Error::other(what.to_string());
        let (row, dir) = self
            .shelf_of(project)
            .ok_or_else(|| other("that project is no longer in the list"))?;
        match conversations::unarchive_in(&dir, &row.path, id) {
            Ok(true) => {}
            Ok(false) => return Err(other("that conversation is no longer put away")),
            Err(e) => {
                return Err(other(&format!(
                    "could not bring that conversation back ({e}); it is still put away"
                )))
            }
        }
        self.put_away.lock().expect("put-away lock").remove(id);
        // Asking for one of its conversations back is somebody working on the
        // project again, so an archived project comes back up with it.
        self.set_archived(project, false);
        self.scan_conversations_of(project);
        Ok(())
    }

    /// A project's row and the config directory its conversations are kept in.
    fn shelf_of(&self, project: EntityId) -> Option<(Project, std::path::PathBuf)> {
        let row = self.project_row_of(project)?;
        let registry = self.registry();
        let dir = self
            .config_dir_of(&row, registry.as_ref())
            .or_else(conversations::config_dir)?;
        Some((row, dir))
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
