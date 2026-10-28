//! The colours themselves: one palette per variant per colour depth.
//!
//! Five tables rather than one clever function. A palette is read far more
//! often than it is written, and a table you can look at and judge is worth
//! more than a derivation you have to run in your head — particularly for the
//! sixteen-colour ones, where the whole job is picking the least bad of eight
//! hues twice.

use ratatui::style::Color;

use super::Variant;

/// Every colour the app can draw, already resolved. Nothing outside `theme`
/// ever sees one of these fields — call sites name a [`Role`](super::Role).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub accent: Color,
    pub text: Color,
    pub muted: Color,
    pub dim: Color,
    pub done: Color,
    pub wait: Color,
    pub warn: Color,
    pub err: Color,
    pub sel_bg: Color,
    pub sel_fg: Color,
    pub edge: Color,
    pub model: Color,
    pub priority: Color,
}

/// xterm-256 on a dark terminal. The palette the app is designed against.
pub const DARK: Palette = Palette {
    accent: Color::Indexed(75),
    text: Color::Indexed(252),
    muted: Color::Indexed(245),
    dim: Color::Indexed(240),
    done: Color::Indexed(179),
    wait: Color::Indexed(141),
    warn: Color::Indexed(214),
    err: Color::Indexed(203),
    sel_bg: Color::Indexed(237),
    sel_fg: Color::Indexed(231),
    edge: Color::Indexed(239),
    model: Color::Indexed(79),
    priority: Color::Indexed(213),
};

/// Nebula ships ten presets and every one of them assumes a dark terminal;
/// `dim: DarkGray` on white is unreadable. One light palette from day one is
/// cheaper than retrofitting the idea later.
pub const LIGHT: Palette = Palette {
    accent: Color::Indexed(26),
    text: Color::Indexed(235),
    muted: Color::Indexed(241),
    dim: Color::Indexed(247),
    done: Color::Indexed(130),
    wait: Color::Indexed(91),
    warn: Color::Indexed(166),
    err: Color::Indexed(160),
    sel_bg: Color::Indexed(253),
    sel_fg: Color::Indexed(232),
    edge: Color::Indexed(250),
    model: Color::Indexed(29),
    priority: Color::Indexed(163),
};

/// Sixteen colours, dark. `Dim` is the hard one: `DarkGray` is bright black,
/// which on a terminal that renders bright black *as* black is invisible — so
/// dim and muted share `Gray` and lean on the bold that emphasis already adds
/// elsewhere to tell them apart. Four legible colours beat seven where three
/// are guesses.
pub const DARK_16: Palette = Palette {
    accent: Color::LightCyan,
    text: Color::White,
    muted: Color::Gray,
    dim: Color::Gray,
    done: Color::LightGreen,
    wait: Color::LightMagenta,
    warn: Color::Yellow,
    err: Color::LightRed,
    sel_bg: Color::Blue,
    sel_fg: Color::White,
    edge: Color::Gray,
    // Plain cyan beside the accent's light cyan: close, but the accent only
    // ever colours a dot, and this only ever a name.
    model: Color::Cyan,
    // The one bright hue left over.
    priority: Color::LightBlue,
};

/// Sixteen colours, light. The bright variants are what disappear on white, so
/// this is the plain half of the set throughout.
pub const LIGHT_16: Palette = Palette {
    accent: Color::Blue,
    text: Color::Black,
    muted: Color::DarkGray,
    dim: Color::DarkGray,
    done: Color::Green,
    // Magenta is this palette's warning, and the ones left are worse on
    // white; the glyph is what keeps the two apart.
    wait: Color::Cyan,
    warn: Color::Magenta,
    err: Color::Red,
    sel_bg: Color::Cyan,
    sel_fg: Color::Black,
    edge: Color::DarkGray,
    // Every hue that reads on white is spoken for. Blue is the accent's, which
    // colours dots and borders and never a name, so it is the one to share.
    model: Color::Blue,
    // Shared with the warning, which only ever colours a dot; this only ever
    // colours a project's name, and comes with a star beside it.
    priority: Color::Magenta,
};

/// No colour at all. `Reset` is the terminal's own foreground, whatever the
/// user set it to, which is exactly what `NO_COLOR` asks for — and it is why
/// the app never leans on colour alone: every status has a glyph, every
/// selection has a bar, and this palette is the proof that it holds.
pub const MONO: Palette = Palette {
    accent: Color::Reset,
    text: Color::Reset,
    muted: Color::Reset,
    dim: Color::Reset,
    done: Color::Reset,
    wait: Color::Reset,
    warn: Color::Reset,
    err: Color::Reset,
    // Reversed rather than coloured: `selected()` turns a background into a
    // bar, and the terminal's own two colours are the only ones there are.
    sel_bg: Color::Reset,
    sel_fg: Color::Reset,
    edge: Color::Reset,
    model: Color::Reset,
    priority: Color::Reset,
};

impl Palette {
    pub fn for_variant(variant: Variant) -> Palette {
        match variant {
            Variant::Dark => DARK,
            Variant::Light => LIGHT,
        }
    }

    pub fn ansi16(variant: Variant) -> Palette {
        match variant {
            Variant::Dark => DARK_16,
            Variant::Light => LIGHT_16,
        }
    }
}
