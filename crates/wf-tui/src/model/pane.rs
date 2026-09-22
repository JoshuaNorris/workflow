//! The attached pane: which session, its screen, what to call it, and whether
//! its child is gone.
//!
//! The lock is not here: it is one `bool` on `Model`, and its rules — who may
//! set it, who clears it — live in `update/pane.rs`. Scroll state arrives with
//! M3.6.

use ratatui::layout::Rect;

use wf_core::proto::EntityId;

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
}

impl Pane {
    pub fn new(session: EntityId, title: impl Into<String>, screen: RemoteScreen) -> Pane {
        Pane {
            session,
            title: title.into(),
            screen,
            exited: None,
            told: None,
        }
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
