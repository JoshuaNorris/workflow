//! Semantic colour roles (D7).
//!
//! No call site ever names a colour — it names a *role*, and the theme resolves
//! it. That is what lets a light palette exist at all, and it is what Layer 4
//! contributes when it declares a status (it supplies a `Role`, never a
//! `Color`).
//!
//! The palettes are built from 256-indexed colours deliberately: a truecolor
//! misdetection then costs nothing, because there is no truecolor to lose.

pub mod caps;

use ratatui::style::{Color, Modifier, Style};

pub use caps::Caps;

/// What a piece of text *means*, independent of what colour that turns out to be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// Structural emphasis — titles, the active thing.
    Accent,
    /// Ordinary foreground.
    Text,
    /// Present but secondary — labels, counts.
    Muted,
    /// Deliberately easy to skip — finished-and-seen, idle, stopped.
    Dim,
    /// Finished and *not yet seen*. Wants a human; must not be the colour a
    /// terminal teaches you to ignore (D4).
    Done,
    /// Something is degraded but not broken.
    Warn,
    /// Something wants you now.
    Err,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant {
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub variant: Variant,
    accent: Color,
    text: Color,
    muted: Color,
    dim: Color,
    done: Color,
    warn: Color,
    err: Color,
    /// Selection bar.
    pub sel_bg: Color,
    pub sel_fg: Color,
    /// Borders and separators.
    pub edge: Color,
}

impl Theme {
    pub const DARK: Theme = Theme {
        variant: Variant::Dark,
        accent: Color::Indexed(75),
        text: Color::Indexed(252),
        muted: Color::Indexed(245),
        dim: Color::Indexed(240),
        done: Color::Indexed(179),
        warn: Color::Indexed(214),
        err: Color::Indexed(203),
        sel_bg: Color::Indexed(237),
        sel_fg: Color::Indexed(231),
        edge: Color::Indexed(239),
    };

    /// Nebula ships ten presets and every one of them assumes a dark terminal;
    /// `dim: DarkGray` on white is unreadable. One light palette from day one is
    /// cheaper than retrofitting the idea later.
    pub const LIGHT: Theme = Theme {
        variant: Variant::Light,
        accent: Color::Indexed(26),
        text: Color::Indexed(235),
        muted: Color::Indexed(241),
        dim: Color::Indexed(247),
        done: Color::Indexed(130),
        warn: Color::Indexed(166),
        err: Color::Indexed(160),
        sel_bg: Color::Indexed(253),
        sel_fg: Color::Indexed(232),
        edge: Color::Indexed(250),
    };

    /// `dark` | `light` from `WORKFLOW_THEME`, defaulting to dark.
    ///
    /// `auto` is real work on Windows (X10) and lands with the rest of the
    /// theme at M3.8; until then an unrecognised value simply means dark.
    pub fn from_env() -> Theme {
        match std::env::var("WORKFLOW_THEME").as_deref() {
            Ok("light") => Theme::LIGHT,
            _ => Theme::DARK,
        }
    }

    pub fn color(&self, role: Role) -> Color {
        match role {
            Role::Accent => self.accent,
            Role::Text => self.text,
            Role::Muted => self.muted,
            Role::Dim => self.dim,
            Role::Done => self.done,
            Role::Warn => self.warn,
            Role::Err => self.err,
        }
    }

    pub fn style(&self, role: Role) -> Style {
        Style::default().fg(self.color(role))
    }

    /// What a surface of our own is painted with — an overlay's inside, where
    /// nothing else has claimed the cell. The terminal's own background shows
    /// through: a TUI that paints its own is a TUI that fights every profile
    /// its user has ever set up.
    pub fn base(&self) -> Style {
        Style::default().fg(self.text)
    }

    pub fn selected(&self) -> Style {
        Style::default()
            .bg(self.sel_bg)
            .fg(self.sel_fg)
            .add_modifier(Modifier::BOLD)
    }
}
