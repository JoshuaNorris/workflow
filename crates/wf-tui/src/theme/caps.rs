//! What the terminal can actually render: which glyphs, and how many colours.
//!
//! Both questions are the same shape — guess from the environment, let the user
//! say otherwise, and make the wrong guess cheap. A status dot that arrives as
//! a replacement box is worse than an ASCII one, and a 256-indexed grey on a
//! terminal with sixteen colours is worse than a plain one.

use ratatui::symbols::border;

/// How many colours the terminal has, as far as anyone can tell.
///
/// Ordered least to most, so `depth >= Depth::Indexed` reads the way it sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Depth {
    /// None. Everything is the terminal's own foreground, and emphasis is bold
    /// and reverse video — which is what a monochrome terminal has always used
    /// and what `NO_COLOR` is asking for.
    Mono,
    /// The original sixteen. A 256-indexed grey either lands on the wrong
    /// colour here or is dropped entirely, so the palette changes rather than
    /// the call sites.
    Ansi16,
    /// xterm's 256. What the app is designed against.
    Indexed,
    /// 24-bit. Nothing uses it yet — the palettes are indexed on purpose (D7),
    /// so a misdetection costs nothing — but it is the answer to "is 256 safe",
    /// which is the question that matters.
    TrueColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub unicode: bool,
    pub color: Depth,
}

impl Caps {
    pub const UNICODE: Caps = Caps {
        unicode: true,
        color: Depth::Indexed,
    };
    pub const ASCII: Caps = Caps {
        unicode: false,
        color: Depth::Indexed,
    };

    /// Windows Terminal, VS Code's xterm.js and any modern *nix terminal all do
    /// unicode and 256 colours; the conhost-shaped exceptions and CI logs get
    /// an opt-out rather than a guess.
    pub fn detect() -> Caps {
        Caps {
            unicode: !flag("WORKFLOW_ASCII"),
            color: Depth::detect(),
        }
    }

    pub fn pick(&self, unicode: char, ascii: char) -> char {
        if self.unicode {
            unicode
        } else {
            ascii
        }
    }

    /// What goes between two things on one line: `a · b`, or `a - b` where
    /// the middot would be a replacement box. Four call sites wanted their own
    /// copy of this and three of them forgot to ask about unicode.
    pub fn separator(&self) -> &'static str {
        if self.unicode {
            " · "
        } else {
            " - "
        }
    }

    /// The characters every box on screen is drawn with.
    ///
    /// ratatui ships no ASCII set, so [`ASCII_BORDER`] is ours. Box-drawing
    /// characters survive more terminals than the status glyphs do — they are
    /// in CP437, so even a conhost raster font has them — but `WORKFLOW_ASCII`
    /// is a promise that the whole screen is ASCII, and a frame with three
    /// unicode characters in it has not kept that promise.
    pub fn borders(&self) -> border::Set<'static> {
        if self.unicode {
            border::PLAIN
        } else {
            ASCII_BORDER
        }
    }
}

/// An on/off environment variable, spelled the way `WORKFLOW_MOUSE` is.
///
/// Unset or empty is off, and so are the words for off — because
/// `WORKFLOW_ASCII=0` meaning "yes, ASCII" is the kind of thing nobody finds
/// until they have spent ten minutes on it.
fn flag(name: &str) -> bool {
    match std::env::var(name) {
        Ok(value) => !matches!(
            value.to_ascii_lowercase().as_str(),
            "" | "off" | "0" | "false" | "no"
        ),
        Err(_) => false,
    }
}

/// `+-|`, the way every terminal that cannot do better has always drawn a box.
pub const ASCII_BORDER: border::Set<'static> = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

impl Depth {
    /// **Only an explicit signal downgrades.** Anything unrecognised is 256,
    /// because that is what every terminal anyone runs this in has had for
    /// years, and because guessing low on a capable terminal is a visible
    /// regression while guessing high on an incapable one is what the override
    /// is for.
    pub fn detect() -> Depth {
        let var = |name| std::env::var(name).unwrap_or_default();
        if let Some(depth) = Depth::named(&var("WORKFLOW_COLOR")) {
            return depth;
        }
        // The NO_COLOR convention: set and non-empty means no colour at all.
        if !var("NO_COLOR").is_empty() {
            return Depth::Mono;
        }
        Depth::from_term(
            &var("COLORTERM"),
            &var("TERM"),
            std::env::var_os("WT_SESSION").is_some(),
        )
    }

    /// `mono` | `16` | `256` | `true` from an override.
    pub fn named(value: &str) -> Option<Depth> {
        match value {
            "mono" | "none" | "0" => Some(Depth::Mono),
            "16" | "ansi" => Some(Depth::Ansi16),
            "256" => Some(Depth::Indexed),
            "true" | "truecolor" | "24bit" => Some(Depth::TrueColor),
            _ => None,
        }
    }

    /// The guess, as a pure function of the three things it is guessing from,
    /// so the table below can be a test rather than a paragraph.
    pub fn from_term(colorterm: &str, term: &str, windows_terminal: bool) -> Depth {
        if matches!(colorterm, "truecolor" | "24bit") || windows_terminal {
            return Depth::TrueColor;
        }
        match term {
            // `dumb` is what a terminal says when it means it. `linux` is the
            // bare VT on a Linux console: sixteen colours, and it will render
            // a 256 escape as literal text.
            "dumb" => Depth::Mono,
            "linux" | "vt100" | "vt220" | "ansi" => Depth::Ansi16,
            _ => Depth::Indexed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_terminal_is_assumed_capable() {
        // The failure mode this chooses: a conhost user sets WORKFLOW_COLOR
        // once, rather than every Windows Terminal user losing their palette.
        assert_eq!(Depth::from_term("", "", false), Depth::Indexed);
        assert_eq!(
            Depth::from_term("", "xterm-256color", false),
            Depth::Indexed
        );
    }

    #[test]
    fn windows_terminal_is_recognised_without_a_term_variable() {
        // It sets neither TERM nor COLORTERM, and it does truecolor.
        assert_eq!(Depth::from_term("", "", true), Depth::TrueColor);
    }

    #[test]
    fn a_terminal_that_says_it_cannot_is_believed() {
        assert_eq!(Depth::from_term("", "dumb", false), Depth::Mono);
        assert_eq!(Depth::from_term("", "linux", false), Depth::Ansi16);
    }

    #[test]
    fn colorterm_wins_over_a_modest_term() {
        assert_eq!(
            Depth::from_term("truecolor", "xterm", false),
            Depth::TrueColor
        );
    }

    #[test]
    fn the_override_spells_it_the_ways_people_write_it() {
        assert_eq!(Depth::named("mono"), Some(Depth::Mono));
        assert_eq!(Depth::named("16"), Some(Depth::Ansi16));
        assert_eq!(Depth::named("256"), Some(Depth::Indexed));
        assert_eq!(Depth::named("truecolor"), Some(Depth::TrueColor));
        assert_eq!(Depth::named("lots"), None);
    }

    #[test]
    fn depths_compare_in_the_order_they_are_written() {
        assert!(Depth::Indexed > Depth::Ansi16);
        assert!(Depth::Ansi16 > Depth::Mono);
    }
}
