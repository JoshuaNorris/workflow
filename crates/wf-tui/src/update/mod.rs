//! `Msg` in, mutation and effects out. Dispatch only.
//!
//! The one place in the crate allowed to hold `&mut Model`. It takes no `Frame`,
//! no `Rect` and no terminal — which is why the whole UI can be driven from a
//! test with a list of keys, and why swapping the loop underneath it changes
//! nothing here.

mod agent;
mod carry;
mod daemon;
mod hours;
mod mouse;
mod overlay;
mod pane;
mod projects;
mod tree;

pub use agent::harness;
pub use mouse::WHEEL_LINES;

use crate::input::route::{route, settle, Route};
use crate::model::Model;
use crate::msg::{Effect, Msg, Repaint};

/// The same request for each copy of a linked project (M3.27): one `Send`
/// when there is one copy, exactly as before there were links, and one
/// `SendAll` otherwise.
pub(crate) fn send_all(mut reqs: Vec<wf_core::proto::Request>) -> Effect {
    if reqs.len() == 1 {
        Effect::Send(reqs.remove(0))
    } else {
        Effect::SendAll(reqs)
    }
}

pub fn update(m: &mut Model, msg: Msg, fx: &mut Vec<Effect>) {
    match msg {
        Msg::Key(chord) => {
            // Any key puts away what was highlighted; it has been copied.
            if let Some(p) = &mut m.pane {
                p.selection = None;
            }
            let routed = route(m, chord, fx);
            dispatch(m, routed, fx);
        }
        // Nothing to change: the next frame measures the new size and
        // `apply_layout` feeds it back. The message exists to force that
        // frame — and to take the modes with it, because a resize is the one
        // moment the app is told the host terminal has been through something
        // (T12).
        Msg::Resize => fx.push(Effect::Repaint(Repaint::Routine)),
        Msg::Mouse(event) => mouse::mouse(m, event, fx),
        Msg::Paste(text) => paste(m, &text, fx),
        Msg::Link(event) => daemon::link(m, event, fx),
        Msg::Daemon(event) => daemon::event(m, crate::hosts::ids::LOCAL, event, fx),
        Msg::HostLink(host, event) => daemon::host_link(m, host, event),
        Msg::HostDaemon(host, event) => daemon::event(m, host, event, fx),
        Msg::Links(links) => {
            if m.world.adopt_links(links) {
                m.rebuild_tree();
            }
        }
        // Not the model's business. It is a knock on the loop's door from a
        // panic hook, and the loop reads the state it stands for rather than
        // anything carried here (T21).
        Msg::FellOver => {}
    }
}

/// Pasted text goes to the topmost overlay, and whatever it answers is settled
/// the same way a key's answer is. Only if it passes does the pane see it.
fn paste(m: &mut Model, text: &str, fx: &mut Vec<Effect>) {
    if m.overlays.last().is_some() {
        let outcome = m
            .overlays
            .last_mut()
            .expect("just checked")
            .on_paste(text, fx);
        if let Some(routed) = settle(m, outcome) {
            dispatch(m, routed, fx);
            return;
        }
    }
    pane::paste(m, text, fx);
}

fn dispatch(m: &mut Model, routed: Route, fx: &mut Vec<Effect>) {
    match routed {
        // Close everything and give the tree the keyboard back — the reason
        // the hatch can never trap anyone.
        Route::Hatch => {
            m.overlays.clear();
            m.pane_locked = false;
        }
        // The overlay already did whatever it does, in `on_key`.
        Route::Overlay => {}
        Route::Pane(chord) => pane::key(m, chord, fx),
        Route::Action(action) => tree::apply(m, action, fx),
        Route::Unhandled(chord) => m.last_unhandled = Some(chord),
    }
}
