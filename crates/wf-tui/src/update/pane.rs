//! The pane: which session it shows, what is typed into it, who has the
//! keyboard, and how far back it is scrolled.

use wf_core::proto::{EntityId, Request};
use wf_core::screen::Line;

use crate::input::KeyChord;
use crate::model::tree::{Node, NodeKind};
use crate::model::{Link, Model, Pane};
use crate::msg::Effect;
use crate::term::{encode_key, encode_paste, RemoteScreen, ScreenView};

/// What a session is attached at when nothing has been measured yet.
const FALLBACK_SIZE: (u16, u16) = (80, 24);

/// History asked for beyond what the view needs, above it, so scrolling on
/// does not wait on a round trip for every few lines.
const FETCH_AHEAD: u64 = 200;
/// The most history asked for at once.
const FETCH_MAX: u64 = 1000;

/// Show the session the selection is on.
///
/// On a session, that session. On a project, the pane keeps what it shows if
/// that lives beneath it, and otherwise shows the first session that does —
/// so opening the app on a project already shows its shell. Only while
/// connected: attaching is a request to the daemon.
///
/// **On a conversation with nothing running, the pane shows nothing.** Leaving
/// the last one up would put a different conversation's screen beside the
/// row's name, and Enter would then type into it.
pub fn follow(m: &mut Model, fx: &mut Vec<Effect>) {
    // Only while the daemon that owns the row is there: attaching is a
    // request to it.
    if m.tree.is_empty() || *m.selected_link() != Link::Up {
        return;
    }
    let selected = m.tree.selected();
    let target = if m.tree.node(selected).kind == NodeKind::Session {
        if !has_a_screen(m, m.tree.node(selected)) {
            if let Some(pane) = m.pane.take() {
                m.pane_locked = false;
                fx.push(Effect::Send(Request::Detach {
                    session: pane.session,
                }));
            }
            return;
        }
        Some(selected)
    } else {
        let shown = m.pane.as_ref().and_then(|p| m.tree.find(p.session.0));
        if shown.is_some_and(|id| m.tree.is_within(id, selected)) {
            return;
        }
        m.tree
            .first_session_where(selected, &|n| has_a_screen(m, n))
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

/// Whether a session row has a process behind it to attach to. Read under the
/// waiting mark: a saved conversation marked as waiting is drawn as waiting,
/// and attaching to it got "no session N" back after the daemon had looked
/// for one for five seconds.
fn has_a_screen(m: &Model, node: &Node) -> bool {
    let status = if node.status == Some(crate::harness::WAITING) {
        m.world.unmarked(m.harness, EntityId(node.key))
    } else {
        node.status
    };
    crate::harness::has_a_screen(status)
}

/// Ask the daemon for the pane's session, at the pane's size. Also how a pane
/// that survived a lost connection gets its screen back: the daemon starts
/// every attach with the whole screen.
pub fn attach(m: &mut Model, fx: &mut Vec<Effect>) {
    let Some(pane) = &mut m.pane else { return };
    let (cols, rows) = pane.size();
    pane.told = Some((cols, rows));
    // Whatever was asked for before is not coming on this connection.
    pane.asking = None;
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

/// A key for the child, spelled the way its current modes want it. Typing
/// goes back to the live screen first: nobody types into output they cannot
/// see (tmux does the same).
pub fn key(m: &mut Model, chord: KeyChord, fx: &mut Vec<Effect>) {
    let Some(pane) = &mut m.pane else { return };
    pane.to_live();
    if let Some(bytes) = encode_key(chord, pane.screen.input_modes()) {
        fx.push(Effect::PaneWrite(bytes));
    }
}

/// Move the view `delta` lines, up when negative, and ask for whatever history
/// that brings into sight.
pub fn scroll(m: &mut Model, delta: i64, fx: &mut Vec<Effect>) {
    let Some(pane) = &mut m.pane else { return };
    if pane.scroll_by(delta) {
        fetch(m, fx);
    }
}

/// A page up or down: the pane's height less one line, which stays in view
/// as the thread to follow.
pub fn page(m: &mut Model, up: bool, fx: &mut Vec<Effect>) {
    let Some(pane) = &m.pane else { return };
    let page = (pane.size().1 as i64 - 1).max(1);
    scroll(m, if up { -page } else { page }, fx);
}

/// Back to the live screen. False when it was already there.
pub fn to_live(m: &mut Model) -> bool {
    let Some(pane) = m.pane.as_mut().filter(|p| p.is_scrolled()) else {
        return false;
    };
    pane.to_live();
    true
}

/// The screen changed: keep the view on real lines, and ask for any history
/// it is now looking at.
pub fn screen_changed(m: &mut Model, fx: &mut Vec<Effect>) {
    if let Some(pane) = &mut m.pane {
        pane.settle();
    }
    fetch(m, fx);
}

/// History the daemon sent back.
pub fn history(m: &mut Model, epoch: u32, from: u64, lines: Vec<Line>, fx: &mut Vec<Effect>) {
    let Some(pane) = &mut m.pane else { return };
    pane.asking = None;
    pane.screen.receive(epoch, from, lines);
    fetch(m, fx);
}

/// Ask for the history in view that has not arrived, and some above it —
/// once. Nothing while following the live screen, which needs none.
fn fetch(m: &mut Model, fx: &mut Vec<Effect>) {
    if m.pane_link().is_down() {
        return;
    }
    let Some(pane) = &mut m.pane else { return };
    if !pane.is_scrolled() {
        return;
    }
    let top = pane.view_top();
    let rows = pane.size().1 as u64;
    let Some((first, last)) = pane.screen.missing(top, top + rows) else {
        return;
    };
    let from = first.saturating_sub(FETCH_AHEAD).max(pane.screen.oldest());
    let ask = (pane.screen.epoch(), from);
    if pane.asking == Some(ask) {
        return;
    }
    pane.asking = Some(ask);
    let count = (last + 1 - from).min(FETCH_MAX) as u16;
    fx.push(Effect::Send(Request::History {
        session: pane.session,
        from,
        count,
    }));
}

/// A paste the overlays did not want: into the pane, or nowhere.
///
/// Never to the tree, deliberately: replayed as keys, a paste would fire
/// whatever bindings its letters happen to hit, and one Enter or Esc in the
/// clipboard would open the pane or quit the app. An overlay with a text field
/// is the one other place pasted text means anything, and it is offered first,
/// in `update::paste`.
pub fn paste(m: &mut Model, text: &str, fx: &mut Vec<Effect>) {
    if !m.pane_locked {
        return;
    }
    let Some(pane) = &mut m.pane else { return };
    pane.to_live();
    fx.push(Effect::PaneWrite(encode_paste(
        text,
        pane.screen.input_modes(),
    )));
}
