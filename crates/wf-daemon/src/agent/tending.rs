//! What is done to a supervised session once it is running: saying something
//! to it, closing its hook channel, and putting its checkout away.
//!
//! The thread that matters here is that none of it may block the daemon's
//! runtime. A prompt is handed to the session's writer rather than written
//! (T4), and reclaiming a worktree ends what is running in it first, because
//! on Windows a live process's working directory cannot be removed at all.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use wf_agent::worktree;
use wf_core::proto::{Entity, EntityId};

use crate::daemon::Daemon;

/// How long after a prompt the Enter goes in.
///
/// Separate from the paste on purpose (L4 D7): every agent TUI gets confused by
/// a paste that ends in a carriage return, because it reads it as submit
/// halfway through. The gap is what makes them two events.
pub const ENTER_DELAY: Duration = Duration::from_millis(150);

impl Daemon {
    /// Say something to a live session without attaching to it.
    ///
    /// Needs a runtime: the Enter goes in after the paste, on a timer.
    ///
    /// Called straight from the connection loop, which is only safe because
    /// the paste is handed to the session's writer rather than written here
    /// (T4). It was the other door into the same bug as `Input`: a prompt is
    /// the one thing a person sends that is routinely megabytes long, and it
    /// stalled every other client for as long as the child took to read it.
    /// The Enter still lands after the text — both go down the same queue, in
    /// the order they were handed over.
    pub fn prompt(&self, id: EntityId, text: &str) {
        let Some(session) = self.session(id) else {
            return;
        };
        let text = sanitize(text);
        if text.is_empty() {
            return;
        }
        session.paste(&text);
        tokio::spawn(async move {
            tokio::time::sleep(ENTER_DELAY).await;
            session.write(b"\r");
        });
    }

    /// Put a worktree away: end what is running in it, then remove it.
    ///
    /// Refused for a checkout we did not cut. That asymmetry is the whole
    /// reason ownership is recorded on the row: a project's own working
    /// directory is where the user works, and nothing here may touch it.
    pub fn reclaim(self: &Arc<Self>, id: EntityId) -> io::Result<()> {
        let (project, path, ours) = self
            .with_world(|entities| {
                entities.iter().find_map(|e| match e {
                    Entity::Worktree(w) if w.id == id => {
                        Some((w.project, PathBuf::from(&w.path), w.ours))
                    }
                    _ => None,
                })
            })
            .ok_or_else(|| io::Error::other("no such worktree"))?;
        if !ours {
            return Err(io::Error::other(
                "that checkout was not made here, so it is not ours to remove",
            ));
        }

        // First, because on Windows a live process's working directory cannot
        // be removed at all — not by git, and not by anything else.
        let running: Vec<EntityId> = self.with_world(|entities| {
            entities
                .iter()
                .filter_map(|e| match e {
                    Entity::Session(s) if s.parent == id => Some(s.id),
                    _ => None,
                })
                .collect()
        });
        self.end_sessions(&running);

        let (_, repo) = self.locate(project)?;
        let _settling = self.checkout_lock();
        worktree::remove(&repo, &path)?;
        self.remove_entity(id);
        Ok(())
    }

    /// Close an agent's hook channel: the token it reported with, and the file
    /// that told it where. What we know about it stays, so the conversation can
    /// still be picked up again.
    pub(crate) fn retire_agent(&self, id: EntityId) {
        if let Some(server) = self.hooks.get() {
            server.forget(id.0);
        }
        let settings = self
            .agents
            .lock()
            .expect("agents lock")
            .get_mut(&id)
            .and_then(|agent| agent.settings.take());
        if let Some(path) = settings {
            let _ = std::fs::remove_file(path);
        }
    }

    /// The same, and forget the session entirely. For a row that is going away.
    pub(crate) fn forget_agent(&self, id: EntityId) {
        self.retire_agent(id);
        self.agents.lock().expect("agents lock").remove(&id);
    }

    /// The project an entity belongs to, and the directory it stands for.
    pub(crate) fn locate(&self, id: EntityId) -> io::Result<(EntityId, PathBuf)> {
        self.with_world(|entities| {
            entities.iter().find_map(|e| match e {
                Entity::Project(p) if p.id == id => Some((p.id, PathBuf::from(&p.path))),
                Entity::Worktree(w) if w.id == id => Some((w.project, PathBuf::from(&w.path))),
                _ => None,
            })
        })
        .ok_or_else(|| io::Error::other("nothing to start an agent in"))
    }
}

/// A prompt, made safe to paste into a terminal.
///
/// Escapes and control bytes are stripped: pasted text must arrive as text, and
/// an escape sequence in it would reach the CLI as keystrokes — which is a way
/// to make an agent do something nobody typed. Newlines and tabs stay, because
/// a multi-line prompt is an ordinary thing to send.
pub fn sanitize(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn an_escape_in_a_prompt_never_reaches_the_child() {
        let sneaky = "do the thing\u{1b}[200~\u{1b}]0;title\u{7}";
        let clean = sanitize(sneaky);
        assert!(!clean.contains('\u{1b}'), "{clean:?}");
        assert!(!clean.contains('\u{7}'), "{clean:?}");
        assert!(clean.starts_with("do the thing"));
    }

    #[test]
    fn a_multi_line_prompt_stays_multi_line() {
        assert_eq!(
            sanitize("first\r\nsecond\n\tthird"),
            "first\nsecond\n\tthird"
        );
    }

    #[test]
    fn nothing_worth_sending_is_nothing() {
        assert!(sanitize("  \r\n ").is_empty());
        assert!(sanitize("\u{1b}\u{1b}").is_empty());
    }
}
