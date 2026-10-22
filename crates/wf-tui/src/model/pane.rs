//! The attached pane: which session, its screen, what to call it, whether its
//! child is gone, and how far back it is scrolled.
//!
//! The lock is not here: it is one `bool` on `Model`, and its rules — who may
//! set it, who clears it — live in `update/pane.rs`.
//!
//! **The scroll offset lives here, not in the screen** (L3 D6). It is a line
//! number, not a distance from the bottom, so a pane scrolled back stays on
//! the same lines while output arrives underneath it.

use ratatui::layout::Rect;

use wf_core::proto::EntityId;

use super::select::Selection;
use crate::term::{RemoteScreen, ScreenView};

pub struct Pane {
    pub session: EntityId,
    /// What the pane's border calls it.
    pub title: String,
    pub screen: RemoteScreen,
    /// `Some` once the child has exited; the inner value is its exit code, when
    /// the platform gave one. The screen is kept — the last thing a program
    /// printed is usually why it exited.
    pub exited: Option<Option<i32>>,
    /// The size the daemon was last told for this session. The loop compares
    /// it with the screen's to decide whether a resize is owed.
    pub told: Option<(u16, u16)>,
    /// The line number at the top of the view while scrolled back; `None`
    /// while following the live screen.
    scroll: Option<u64>,
    /// History asked for and not yet answered, as `(epoch, from)`, so the same
    /// lines are not asked for again on every frame while they are on the way.
    pub asking: Option<(u32, u64)>,
    /// Text highlighted with the mouse, while the button is held and after it
    /// has come up and the text been copied. Cleared by the next click or key.
    pub selection: Option<Selection>,
}

impl Pane {
    pub fn new(session: EntityId, title: impl Into<String>, screen: RemoteScreen) -> Pane {
        Pane {
            session,
            title: title.into(),
            screen,
            exited: None,
            told: None,
            scroll: None,
            asking: None,
            selection: None,
        }
    }

    /// The line number at the top of the view.
    pub fn view_top(&self) -> u64 {
        self.scroll.unwrap_or_else(|| self.screen.live_top())
    }

    pub fn is_scrolled(&self) -> bool {
        self.scroll.is_some()
    }

    /// How far above the live screen the view is, in lines.
    pub fn lines_back(&self) -> u64 {
        self.screen.live_top().saturating_sub(self.view_top())
    }

    /// Move the view `delta` lines — up when negative — within the history
    /// held. Reaching the live screen goes back to following it. Returns
    /// whether the view moved.
    pub fn scroll_by(&mut self, delta: i64) -> bool {
        let before = self.view_top();
        let (oldest, live) = (self.screen.oldest(), self.screen.live_top());
        let top = before
            .saturating_add_signed(delta)
            .clamp(oldest.min(live), live);
        self.scroll = (top < live).then_some(top);
        top != before
    }

    pub fn to_live(&mut self) {
        self.scroll = None;
    }

    /// Keep the view honest after the screen changed: history that has gone
    /// takes the view to the oldest line left, and the alternate screen,
    /// which has no history, takes it back to live.
    pub fn settle(&mut self) {
        let Some(top) = self.scroll else { return };
        if self.screen.alt_screen() {
            self.scroll = None;
            return;
        }
        let top = top.max(self.screen.oldest());
        self.scroll = (top < self.screen.live_top()).then_some(top);
    }

    /// Columns and rows of the screen, which is the size the child should be.
    pub fn size(&self) -> (u16, u16) {
        self.screen.grid_size()
    }

    /// Resize the screen to the rect the frame measured. Returns true when that
    /// changed anything, because the frame just drawn is then stale.
    ///
    /// This is the local half of a resize only. The daemon hears about it later
    /// and debounced (L3 D3, X12), from the loop — never from here, and never
    /// from inside a draw.
    pub fn fit(&mut self, rect: Rect) -> bool {
        // Too small to be a terminal. The emulator would clamp it anyway, and
        // then report a size the rect never had.
        if rect.width < 2 || rect.height < 1 {
            return false;
        }
        let size = (rect.width, rect.height);
        if size == self.size() {
            return false;
        }
        self.screen.resize(size.0, size.1);
        true
    }
}
