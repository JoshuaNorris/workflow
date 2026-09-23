//! `Msg` in, mutation and effects out. Dispatch only.
//!
//! The one place in the crate allowed to hold `&mut Model`. It takes no `Frame`,
//! no `Rect` and no terminal — which is why the whole UI can be driven from a
//! test with a list of keys, and why swapping the loop underneath it changes
//! nothing here.

mod daemon;
mod mouse;
mod overlay;
mod pane;
mod tree;

pub use mouse::WHEEL_LINES;

use crate::input::route::{route, Route};
use crate::model::Model;
use crate::msg::{Effect, Msg};

pub fn update(m: &mut Model, msg: Msg, fx: &mut Vec<Effect>) {
    match msg {
        Msg::Key(chord) => {
            let routed = route(m, chord, fx);
            dispatch(m, routed, fx);
        }
        // Nothing to change: the next frame measures the new size and
        // `apply_layout` feeds it back. The message exists to force that frame.
        Msg::Resize => {}
        Msg::Mouse(event) => mouse::mouse(m, event, fx),
        Msg::Paste(text) => pane::paste(m, &text, fx),
        Msg::Link(event) => daemon::link(m, event, fx),
        Msg::Daemon(event) => daemon::event(m, event, fx),
    }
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
