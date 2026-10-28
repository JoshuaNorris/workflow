//! Asking where the time went, and showing the answer (M2.9).
//!
//! The same shape as the archived list: a key asks this machine's daemon, the
//! wish is kept on the model, and the answer puts up the panel — or is
//! dropped, when nobody here asked or something else has the screen.

use wf_core::proto::{Request, TimeReport};

use crate::model::time::TimeView;
use crate::model::Model;
use crate::msg::Effect;
use crate::overlay::Hours;

/// `c`, and every step the panel takes: ask for that day or week.
pub fn show(m: &mut Model, view: TimeView, fx: &mut Vec<Effect>) {
    let view = if view.week {
        // A week is named by its Monday, whatever day it was reached from.
        TimeView {
            day: view.range().0,
            week: true,
        }
    } else {
        view
    };
    let (from, to) = view.range();
    m.asked_time = Some(view);
    fx.push(Effect::Send(Request::Time { from, to }));
}

/// The daemon's answer. Only to a question this client asked, and only while
/// nothing else is on screen, for the same reason as the archived list.
pub fn offer(m: &mut Model, report: TimeReport) {
    let Some(view) = m.asked_time.take() else {
        return;
    };
    if !m.overlays.is_empty() {
        return;
    }
    m.overlays.push(Box::new(Hours::new(view, &report)));
}
