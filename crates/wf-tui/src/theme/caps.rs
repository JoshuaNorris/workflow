//! What the terminal can actually render.
//!
//! Only the glyph question matters at M3.1: a status dot that arrives as a
//! replacement box is worse than an ASCII one. Layer 4 hands us a
//! `Glyph { unicode, ascii }` pair and this is what chooses between them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub unicode: bool,
}

impl Caps {
    pub const UNICODE: Caps = Caps { unicode: true };
    pub const ASCII: Caps = Caps { unicode: false };

    /// Windows Terminal, VS Code's xterm.js and any modern *nix terminal all do
    /// unicode; the conhost-shaped exceptions and CI logs get an opt-out rather
    /// than a guess.
    pub fn detect() -> Caps {
        if std::env::var_os("WORKFLOW_ASCII").is_some() {
            Caps::ASCII
        } else {
            Caps::UNICODE
        }
    }

    pub fn pick(&self, unicode: char, ascii: char) -> char {
        if self.unicode {
            unicode
        } else {
            ascii
        }
    }
}
