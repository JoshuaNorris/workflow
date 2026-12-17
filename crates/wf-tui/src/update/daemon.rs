//! Word from the daemon, and about the connection to it.
//!
//! The tree is rebuilt from the world on every change to either, so a
//! disconnected daemon shows as disconnected sessions without anything having
//! to remember to repaint them.

use wf_core::proto::{Event, Request};

use crate::hosts::ids::{host_of, HostNo, LOCAL};
use crate::model::{Link, Model};
use crate::msg::{Effect, LinkEvent};
use crate::overlay::Confirm;

/// What a panel about a failed request is called — and how the next one knows
/// to replace it rather than pile on.
const TROUBLE: &str = "that did not work";

use super::{carry, hours, pane, projects};

pub fn link(m: &mut Model, event: LinkEvent, fx: &mut Vec<Effect>) {
    match event {
        LinkEvent::Up => {
            m.link = Link::Up;
            // The snapshot that answers this re-attaches the pane.
            fx.push(Effect::Send(Request::Subscribe));
        }
        // Only a host's link says this; this machine's replaces its daemon.
        LinkEvent::Down(reason) | LinkEvent::OutOfDate(reason) => {
            // Nothing to type into: keys would go nowhere, and a lock that
            // swallows them says the opposite. Unless the pane is showing
            // another machine's session, whose daemon is still there.
            if m.pane
                .as_ref()
                .is_none_or(|p| host_of(p.session.0) == LOCAL)
            {
                m.pane_locked = false;
            }
            m.link = Link::Down(reason);
            projects::shelf_lost(m, LOCAL);
        }
        // Held for the link to come back, and it did not. Nothing about the
        // connection has changed — it is still down, and was already said so —
        // and the tree looks no different; what is new is that something a
        // person chose is not going to happen, which is the panel's business
        // and not the tree's.
        LinkEvent::Failed(message) => {
            trouble(m, message);
            return;
        }
    }
    m.rebuild_tree();
}

/// The connection to another machine's daemon came up or went down (M3.21).
///
/// Its own function because almost nothing here is the local link's: a host's
/// link subscribes for itself, so `Up` asks for nothing, and `Down` takes the
/// keyboard back only from a pane showing that host's session — a machine
/// across the network going away is no reason to stop typing into this one.
pub fn host_link(m: &mut Model, host: HostNo, event: LinkEvent) {
    let link = match event {
        LinkEvent::Up => Link::Up,
        LinkEvent::Down(reason) => Link::Down(reason),
        LinkEvent::OutOfDate(reason) => Link::OutOfDate(reason),
        LinkEvent::Failed(message) => {
            trouble(m, message);
            return;
        }
    };
    if link.is_down()
        && m.pane
            .as_ref()
            .is_some_and(|p| host_of(p.session.0) == host)
    {
        m.pane_locked = false;
    }
    if link.is_down() {
        projects::shelf_lost(m, host);
    }
    m.world.set_host_link(host, link);
    m.rebuild_tree();
}

/// What a daemon said. `host` is which one: [`crate::hosts::ids::LOCAL`] for
/// this machine's, which is every event there is without a hosts file. A
/// host's events arrive with their ids already tagged.
pub fn event(m: &mut Model, host: HostNo, event: Event, fx: &mut Vec<Effect>) {
    match event {
        Event::Snapshot { entities } => {
            // A fresh subscription is the daemon's whole word on the order, and
            // a held project is a preview of one it has not been told about.
            m.reordering = None;
            m.world.replace_host(host, entities);
            m.rebuild_tree();
            // Every snapshot starts a fresh subscription — a new connection,
            // or a client that fell behind — so a pane that is still in the
            // world is attached again, and one that is not is let go. Only a
            // pane on the daemon that sent it: another daemon's snapshot says
            // nothing about this one's sessions.
            match &m.pane {
                Some(p) if host_of(p.session.0) != host => {}
                Some(p) if m.world.contains(p.session) => pane::attach(m, fx),
                Some(_) => drop_pane(m),
                None => {}
            }
            pane::follow(m, fx);
        }
        Event::Upserted(entity) => {
            m.world.upsert(entity);
            m.rebuild_tree();
            pane::follow(m, fx);
        }
        Event::Ordered { projects } => {
            // Somebody moved a project — possibly this client, and then it
            // is already in this order. Not while this client is holding one
            // itself: what it is showing is a move not yet placed, and it
            // sends the whole order when it is.
            if m.reordering.is_none() {
                m.world.set_project_order(&projects);
                m.rebuild_tree();
            }
        }
        Event::Archived {
            project,
            conversations,
        } => projects::offer(m, project, conversations),
        Event::Removed(id) => {
            m.world.remove(id);
            if m.pane.as_ref().is_some_and(|p| p.session == id) {
                drop_pane(m);
            }
            m.rebuild_tree();
            pane::follow(m, fx);
        }
        Event::Screen(frame) => {
            // A frame from a session the pane has just moved away from is
            // still in flight; it is not this pane's.
            if let Some(p) = m.pane.as_mut().filter(|p| p.session == frame.session) {
                p.screen.apply(&frame);
                pane::screen_changed(m, fx);
            }
        }
        Event::History {
            session,
            epoch,
            from,
            lines,
        } => {
            if m.pane.as_ref().is_some_and(|p| p.session == session) {
                pane::history(m, epoch, from, lines, fx);
            }
        }
        // What this client asked for. The row may already be here, or may be
        // one delta behind; either way the cursor ends up on it.
        Event::Started { session } => {
            m.pending_select = Some(session.0);
            m.rebuild_tree();
            pane::follow(m, fx);
        }
        Event::Added { project } => {
            m.pending_select = Some(project.0);
            m.rebuild_tree();
            pane::follow(m, fx);
        }
        Event::Exited { session, code } => {
            if m.pane.as_ref().is_some_and(|p| p.session == session) {
                pane::exited(m, code);
            }
        }
        // Something the app asked for did not happen: a branch that would not
        // cut, a worktree that would not go, a CLI that is not installed. These
        // used to be dropped, which was defensible when the only one meant
        // "attaching a session that has just gone" and the `Removed` behind it
        // explained itself. Now a keypress can fail, and a keypress that does
        // nothing and says nothing is the worst answer available.
        // A list of what was put away that could not be read is the one
        // question a daemon answers with an error, and the rest of the list
        // must not wait on it.
        Event::Error { message } => {
            projects::shelf_lost(m, host);
            trouble(m, message);
        }
        // The handshake is the link task's business. A move is asked for from
        // outside the app (`wf-daemon move`), and the row's new path has
        // already arrived as an `Upserted`.
        Event::Welcome { .. }
        | Event::Incompatible { .. }
        | Event::Moved { .. }
        | Event::Kept(_) => {}
        Event::Carried(done) => carry::carried(m, &done),
        // Only this machine's: a record is kept where its sessions run, and
        // another machine's today would replace this one's every minute.
        Event::Today(report) if host == LOCAL => m.today = Some(report),
        Event::Time(report) if host == LOCAL => hours::offer(m, report),
        Event::Today(_) | Event::Time(_) => {}
    }
}

/// Say that something did not happen.
///
/// One panel, however many go wrong. A burst — every session in a worktree
/// failing to attach as it is reclaimed — would otherwise be one Esc each.
fn trouble(m: &mut Model, message: String) {
    if m.overlays.last().is_some_and(|top| top.title() == TROUBLE) {
        m.overlays.pop();
    }
    m.overlays.push(Box::new(Confirm::say(TROUBLE, message)));
}

fn drop_pane(m: &mut Model) {
    m.pane = None;
    m.pane_locked = false;
}
