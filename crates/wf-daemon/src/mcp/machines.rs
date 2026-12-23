//! Talking to each machine's daemon: this one's over its socket, a box's over
//! the ssh relay the app uses. One connection per tool call, so that a daemon
//! which restarts between two calls costs nothing.

use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Child;
use tokio::time::{timeout, timeout_at, Instant};

use wf_core::proto::{Entity, EntityId, Event, Project, Request, Session, Worktree};
use wf_core::{codec, transport, WIRE_FINGERPRINT};

use crate::boxes::Host;
use crate::carry::hub;

/// How long a machine gets to connect and say what it has.
const HELLO: Duration = Duration::from_secs(25);
/// How long an ordinary request may take.
pub const SOON: Duration = Duration::from_secs(120);

/// A connection to one machine, and what is in its list.
pub struct Talk {
    /// How a reference names it, and what a person calls it.
    pub label: String,
    /// The host's name as the links file has it: empty for this machine.
    pub machine: String,
    pub entities: Vec<Entity>,
    read: Box<dyn AsyncRead + Send + Unpin>,
    write: Box<dyn AsyncWrite + Send + Unpin>,
    /// The ssh behind it, ended with it.
    _ssh: Option<Child>,
}

impl Talk {
    /// To this machine's daemon.
    pub async fn here(address: &str, label: &str) -> Result<Talk, String> {
        let stream = transport::connect(address)
            .await
            .map_err(|_| "Workflow is not running on this machine; open the app".to_string())?;
        let (read, write) = tokio::io::split(stream);
        Talk {
            label: label.to_string(),
            machine: String::new(),
            entities: Vec::new(),
            read: Box::new(read),
            write: Box::new(write),
            _ssh: None,
        }
        .greeted()
        .await
    }

    /// To a box's.
    pub async fn there(host: &Host) -> Result<Talk, String> {
        let (program, args) = crate::boxes::told(host, "relay")
            .ok_or_else(|| format!("there is no way to ask {}", host.name))?;
        let mut command = tokio::process::Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        hub::no_window(command.as_std_mut());
        let mut ssh = command.spawn().map_err(|e| format!("ssh: {e}"))?;
        let (read, write) = (ssh.stdout.take(), ssh.stdin.take());
        Talk {
            label: host.name.clone(),
            machine: host.name.clone(),
            entities: Vec::new(),
            read: Box::new(read.expect("piped")),
            write: Box::new(write.expect("piped")),
            _ssh: Some(ssh),
        }
        .greeted()
        .await
    }

    async fn greeted(mut self) -> Result<Talk, String> {
        let greeting = async {
            let fingerprint = WIRE_FINGERPRINT;
            self.send(&Request::Hello { fingerprint }).await?;
            match self.next().await? {
                Event::Welcome { .. } => self.settle().await,
                Event::Incompatible { .. } => Err(format!(
                    "Workflow on {} is a different version from this one; run `cargo rebuild`, \
                     then start a new session",
                    self.label
                )),
                other => Err(format!(
                    "{} said something out of turn: {other:?}",
                    self.label
                )),
            }
        };
        match timeout(HELLO, greeting).await {
            Ok(done) => done.map(|()| self),
            Err(_) => Err(format!("{} did not answer", self.label)),
        }
    }

    pub async fn send(&mut self, request: &Request) -> Result<(), String> {
        let sent = codec::write(&mut self.write, request).await;
        sent.map_err(|_| format!("{} could not be reached", self.label))
    }

    /// The next thing it says, with the list here kept up with it.
    pub async fn next(&mut self) -> Result<Event, String> {
        let event = codec::read::<_, Event>(&mut self.read).await;
        let Ok(Some(event)) = event else {
            return Err(format!("{} could not be reached, or hung up", self.label));
        };
        match &event {
            Event::Snapshot { entities } => self.entities.clone_from(entities),
            Event::Upserted(new) => match self.entities.iter_mut().find(|e| e.id() == new.id()) {
                Some(old) => old.clone_from(new),
                None => self.entities.push(new.clone()),
            },
            Event::Removed(id) => self.entities.retain(|e| e.id() != *id),
            _ => {}
        }
        Ok(event)
    }

    /// Wait until everything sent so far has been seen to. A request that is
    /// answered only when it fails says so before this returns: the daemon
    /// takes them in order, and the list it is asked for again comes after.
    pub async fn settle(&mut self) -> Result<(), String> {
        self.answer(&Request::Subscribe, SOON, |event| {
            matches!(event, Event::Snapshot { .. }).then_some(())
        })
        .await
    }

    /// Send something that flips a mark.
    pub async fn mark(&mut self, request: Request) -> Result<(), String> {
        self.send(&request).await?;
        self.settle().await
    }

    /// Send something, and wait for the event that answers it.
    pub async fn answer<T>(
        &mut self,
        request: &Request,
        patience: Duration,
        mut answers: impl FnMut(&Event) -> Option<T>,
    ) -> Result<T, String> {
        self.send(request).await?;
        self.until(patience, |event| answers(event)).await
    }

    /// Wait for an event. The connection is of no more use if it does not
    /// come in time, because a read given up half way cannot be gone on with.
    pub async fn until<T>(
        &mut self,
        patience: Duration,
        mut wanted: impl FnMut(&Event) -> Option<T>,
    ) -> Result<T, String> {
        let waiting = async {
            loop {
                let event = self.next().await?;
                if let Event::Error { message } = event {
                    return Err(message);
                }
                if let Some(found) = wanted(&event) {
                    return Ok(found);
                }
            }
        };
        let answered = timeout(patience, waiting).await;
        answered.unwrap_or_else(|_| Err("it was asked for, but nothing came back in time".into()))
    }

    /// The last look at something whose failure comes after its first sign of
    /// success: until rows have stopped going for a moment. The connection is
    /// of no more use after it, as after [`Talk::until`] gives up.
    pub async fn linger(&mut self) -> Result<(), String> {
        const QUIET: Duration = Duration::from_secs(2);
        let end = Instant::now() + Duration::from_secs(30);
        let mut quiet = Instant::now() + QUIET;
        while let Ok(event) = timeout_at(quiet.min(end), self.next()).await {
            match event? {
                Event::Error { message } => return Err(message),
                Event::Removed(_) => quiet = Instant::now() + QUIET,
                _ => {}
            }
        }
        Ok(())
    }

    pub fn projects(&self) -> impl Iterator<Item = &Project> {
        self.entities.iter().filter_map(|e| match e {
            Entity::Project(p) => Some(p),
            _ => None,
        })
    }

    pub fn checkouts(&self) -> impl Iterator<Item = &Worktree> {
        self.entities.iter().filter_map(|e| match e {
            Entity::Worktree(w) => Some(w),
            _ => None,
        })
    }

    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.entities.iter().filter_map(|e| match e {
            Entity::Session(s) => Some(s),
            _ => None,
        })
    }

    pub fn session(&self, id: EntityId) -> Result<&Session, String> {
        let found = self.sessions().find(|s| s.id == id);
        found.ok_or_else(|| "that session is no longer in the list; list them again".into())
    }

    /// The checkout a session runs in, when it is not the project's folder.
    pub fn checkout_of(&self, session: &Session) -> Option<&Worktree> {
        self.checkouts().find(|w| w.id == session.parent)
    }

    pub fn project_of(&self, session: &Session) -> Option<&Project> {
        let id = self
            .checkout_of(session)
            .map_or(session.parent, |w| w.project);
        self.projects().find(|p| p.id == id)
    }

    pub fn sessions_in(&self, project: EntityId) -> impl Iterator<Item = &Session> {
        self.sessions()
            .filter(move |s| self.project_of(s).is_some_and(|p| p.id == project))
    }

    /// How a tool names something of this machine's. Ids are never used twice,
    /// so one kept too long finds nothing rather than something else.
    pub fn name(&self, id: EntityId) -> String {
        format!("{}#{}", self.label, id.0)
    }
}
