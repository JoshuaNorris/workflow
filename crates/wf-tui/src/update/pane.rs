//! The pane: which session it shows, what is typed into it, and who has the
//! keyboard.

use wf_core::proto::{EntityId, Request};

use crate::input::KeyChord;
use crate::model::tree::NodeKind;
use crate::model::{Link, Model, Pane};
use crate::msg::Effect;
use crate::term::{encode_key, encode_paste, RemoteScreen};

/// What a session is attached at when nothing has been measured yet.
const FALLBACK_SIZE: (u16, u16) = (80, 24);

/// Show the session the selection is on.
///
/// On a session, that session. On a project or worktree, the pane keeps what
/// it shows if that lives beneath it, and otherwise shows the first session
/// that does — so opening the app on a project already shows its shell. Only
/// while connected: attaching is a request to the daemon.
pub fn follow(m: &mut Model, fx: &mut Vec<Effect>) {
    if m.link != Link::Up || m.tree.is_empty() {
        return;
    }
    let selected = m.tree.selected();
    let target = if m.tree.node(selected).kind == NodeKind::Session {
        Some(selected)
    } else {
        let shown = m.pane.as_ref().and_then(|p| m.tree.find(p.session.0));
        if shown.is_some_and(|id| m.tree.is_within(id, selected)) {
            return;
        }
        m.tree.first_session(selected)
    };
    let Some(target) = target else { return };
    let node = m.tree.node(target);
    let session = EntityId(node.key);
    if m.pane.as_ref().is_some_and(|p| p.session == session) {
        return;
    }
    let title = node.label.clone();
    let size = m
        .pane
        .as_ref()
        .map(Pane::size)
        .or(m.pane_area)
        .unwrap_or(FALLBACK_SIZE);
    m.pane = Some(Pane::new(session, title, RemoteScreen::new(size.0, size.1)));
    m.pane_locked = false;
    attach(m, fx);
}

/// Ask the daemon for the pane's session, at the pane's size. Also how a pane
/// that survived a lost connection gets its screen back: the daemon starts
/// every attach with the whole screen.
pub fn attach(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(pane) = &mut m.pane else { return };
    let (cols, rows) = pane.size();
    pane.told = Some((cols, rows));
    // A daemon that restarted has a new child behind the same id; if that one
    // has exited as well, the attach says so.
    pane.exited = None;
    fx.push(Effect::Send(Request::Attach {
        session: pane.session,
        cols,
        rows,
    }));
}

pub fn exited(m: &mut Model, code: Option<i32>) {
    if let Some(pane) = &mut m.pane {
        pane.exited = Some(code);
    }
    // Nothing left to type into; a lock would hold the keyboard for no one.
    m.pane_locked = false;
}

/// Give the pane the keyboard, if Enter may. False when it did not, so Enter
/// can fall back to folding the row instead.
pub fn lock(m: &mut Model) -> bool {
    if m.can_lock_pane() {
        m.pane_locked = true;
    }
    m.pane_locked
}

/// A key for the child, spelled the way its current modes want it.
pub fn key(m: &mut Model, chord: KeyChord, fx: &mut Vec<Effect>) {
    let Some(pane) = &m.pane else { return };
    if let Some(bytes) = encode_key(chord, pane.screen.input_modes()) {
        fx.push(Effect::PaneWrite(bytes));
    }
}

/// A paste goes to the pane or nowhere.
///
/// Not to an overlay — none takes text yet (M3.7's jump filter will). And not
/// to the tree, deliberately: replayed as keys, a paste would fire whatever
/// bindings its letters happen to hit, and one Enter or Esc in the clipboard
/// would open the pane or quit the app.
pub fn paste(m: &mut Model, text: &str, fx: &mut Vec<Effect>) {
    if !m.pane_locked || !m.overlays.is_empty() {
        return;
    }
    let Some(pane) = &m.pane else { return };
    fx.push(Effect::PaneWrite(encode_paste(
        text,
        pane.screen.input_modes(),
    )));
}
