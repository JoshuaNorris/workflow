//! The attached pane: a screen, what to call it, and whether its child is gone.
//!
//! The lock is not here yet — it is still the one `bool` on `Model` that the
//! routing chain asks, and M3.4 is where it grows the footer indicator and the
//! rules that make it worth moving. Scroll state arrives with M3.6.

use ratatui::layout::Rect;

use crate::term::{LocalScreen, ScreenView};

pub struct Pane {
    /// What the pane's border calls it.
    pub title: String,
    pub screen: LocalScreen,
    /// `Some` once the child has exited; the inner value is its exit code, when
    /// the platform gave one. The screen is kept — the last thing a program
    /// printed is usually why it exited.
    pub exited: Option<Option<i32>>,
}

impl Pane {
    pub fn new(title: impl Into<String>, screen: LocalScreen) -> Pane {
        Pane {
            title: title.into(),
            screen,
            exited: None,
        }
    }

    /// Columns and rows of the screen, which is the size the child should be.
    pub fn size(&self) -> (u16, u16) {
        self.screen.grid_size()
    }

    /// Resize the screen to the rect the frame measured. Returns true when that
    /// changed anything, because the frame just drawn is then stale.
    ///
    /// This is the local half of a resize only. The child hears about it later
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
