//! The loop: messages in, frames out.
//!
//! `select!` over every source, one `update`, drain the effects, draw when the
//! pacer allows it. Today there is one source — the keyboard — and the loop
//! would be four lines shorter without the runtime. It has the runtime because
//! M3.3 adds a PTY that produces frames with nobody at the keyboard and M3.5
//! adds a daemon that does the same, and the shape that survives those is this
//! one. Adding it now costs a dependency; adding it later costs the loop.
//!
//! The file is named `app.rs` rather than the plan's `loop.rs` for the dull
//! reason that `loop` is a keyword and `mod r#loop` is worse than a rename.
//!
//! Nothing here names a terminal type: `run` is generic over the backend, so the
//! tests drive this exact loop through `TestBackend` rather than a copy of it.

use std::time::Instant;

use ratatui::backend::Backend;
use ratatui::Terminal;
use tokio::sync::mpsc::Receiver;
use tokio::time::sleep_until;

use crate::model::Model;
use crate::msg::{Effect, Msg};
use crate::pacer::Pacer;
use crate::update::update;
use crate::view::{view, LayoutReport};

pub struct App {
    pub model: Model,
    pacer: Pacer,
    /// Something changed and the screen has not caught up.
    dirty: bool,
}

impl App {
    pub fn new(model: Model) -> App {
        App {
            model,
            pacer: Pacer::new(Instant::now()),
            // The first frame has not been drawn.
            dirty: true,
        }
    }

    /// One message through `update`, and whatever it asked for.
    ///
    /// Every message dirties the screen, including one that changes nothing: a
    /// redundant frame costs a diff against a buffer that matches, and the pacer
    /// bounds how often even that can happen.
    pub fn handle(&mut self, msg: Msg) -> Vec<Effect> {
        let mut fx = Vec::new();
        update(&mut self.model, msg, &mut fx);
        self.dirty = true;
        fx
    }

    /// Draw, then apply what the frame measured (Rule 1). Leaves the app dirty
    /// when that moved something, because the frame just drawn is then stale.
    pub fn draw<B: Backend>(&mut self, terminal: &mut Terminal<B>) -> Result<(), B::Error> {
        let mut report = LayoutReport::default();
        let model = &self.model;
        terminal.draw(|frame| view(frame, model, &mut report))?;
        self.dirty = self.model.apply_layout(&report);
        Ok(())
    }
}

/// Runs until something asks to quit or the message source closes.
///
/// Takes the app by reference rather than owning it so a test can look at where
/// it ended up — a loop you cannot inspect after it returns is a loop you can
/// only assert about through the screen.
pub async fn run<B: Backend>(
    app: &mut App,
    terminal: &mut Terminal<B>,
    msgs: &mut Receiver<Msg>,
) -> Result<(), B::Error> {
    loop {
        if app.dirty && app.pacer.try_take(Instant::now()) {
            app.draw(terminal)?;
            continue;
        }

        tokio::select! {
            msg = msgs.recv() => {
                // The source is gone: the terminal reader died or the app is
                // being torn down. Either way there is nothing left to react to.
                let Some(msg) = msg else { return Ok(()) };
                for effect in app.handle(msg) {
                    match effect {
                        Effect::Quit => return Ok(()),
                        // M3.4 encodes these and sends them to the agent.
                        Effect::PaneKey(_) => {}
                    }
                }
            }
            // Only armed when there is a frame waiting on a token; otherwise an
            // idle app would wake sixty times a second to draw nothing.
            _ = sleep_until(frame_deadline(app)), if app.dirty => {}
        }
    }
}

fn frame_deadline(app: &App) -> tokio::time::Instant {
    tokio::time::Instant::from_std(app.pacer.next_token(Instant::now()))
}
