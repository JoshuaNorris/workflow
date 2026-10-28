//! Semantic colour roles (D7).
//!
//! No call site ever names a colour — it names a *role*, and the theme resolves
//! it. That is what lets a light palette exist at all, what lets a
//! sixteen-colour one exist beside it, and what Layer 4 contributes when it
//! declares a status (it supplies a `Role`, never a `Color`).
//!
//! The palettes are built from 256-indexed colours deliberately: a truecolor
//! misdetection then costs nothing, because there is no truecolor to lose.
//!
//! **Dark or light is answered in three places, in this order:** what the user
//! said (`WORKFLOW_THEME`), what the terminal said when asked (`main.rs` puts
//! the background question to it before the first frame), and dark. The
//! override always wins, because the detection is the one part of this that can
//! be wrong — a terminal that does not answer, answers late, or answers a
//! colour that is neither is the normal case, not the exception.

pub mod caps;
pub mod palette;

use ratatui::style::{Color, Modifier, Style};

pub use caps::{Caps, Depth};
pub use palette::Palette;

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
    /// Parked by the person: waiting on something outside the app. Purple, a
    /// hue none of the status colours use.
    Wait,
    /// Something is degraded but not broken.
    Warn,
    /// Something wants you now.
    Err,
    /// A border or a separator. Not "dim text": on a light terminal the grey a
    /// rule wants and the grey a finished session wants are different greys,
    /// and having one role for both is how a light palette ends up with a
    /// border you cannot see or a status you cannot ignore.
    Edge,
    /// A session's name, when the model under it is worth spotting from across
    /// the list. Teal, a hue no status and no structure uses, because it says
    /// nothing about state and must never be read as if it did.
    Model,
    /// The name of a project marked as top priority. Pink, a hue no status
    /// uses, for the same reason as a model's teal: it says what somebody
    /// chose, not what anything is doing.
    Priority,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant {
    Dark,
    Light,
}

/// What the user asked for, before anything has been detected.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Pref {
    Dark,
    Light,
    /// Ask the terminal, and fall back to dark when it will not say.
    #[default]
    Auto,
}

impl Pref {
    /// `dark` | `light` | `auto` from `WORKFLOW_THEME`. Anything else, or
    /// nothing, is auto — which is dark until the terminal says otherwise, so
    /// a typo costs what it always did.
    pub fn from_env() -> Pref {
        Pref::named(std::env::var("WORKFLOW_THEME").unwrap_or_default().as_str())
    }

    pub fn named(value: &str) -> Pref {
        match value {
            "dark" => Pref::Dark,
            "light" => Pref::Light,
            _ => Pref::Auto,
        }
    }

    /// Settle it. `detected` is what the terminal said, when it said anything.
    pub fn resolve(self, detected: Option<Variant>) -> Variant {
        match self {
            Pref::Dark => Variant::Dark,
            Pref::Light => Variant::Light,
            Pref::Auto => detected.unwrap_or(Variant::Dark),
        }
    }
}

impl Variant {
    /// Which variant suits a terminal whose background is this colour.
    ///
    /// Rec. 601 luma, which is the cheap one and the right one here: the
    /// question is "would dark text read on this", and green counts for more
    /// than blue because that is how eyes work, not how RGB does.
    pub fn from_background(r: u8, g: u8, b: u8) -> Variant {
        let luma = 299 * r as u32 + 587 * g as u32 + 114 * b as u32;
        if luma > 1000 * 128 {
            Variant::Light
        } else {
            Variant::Dark
        }
    }

    /// `COLORFGBG`, as the rxvt family and a few others set it:
    /// `foreground;background`, in ANSI colour numbers. Free when it is there,
    /// and it needs no round trip — so it is asked before the terminal is.
    ///
    /// Background 7 and 15 are the white ones; 0–6 and 8–14 are not. A missing
    /// or unparseable value says nothing rather than guessing.
    pub fn from_colorfgbg(value: &str) -> Option<Variant> {
        let background: u8 = value.rsplit(';').next()?.trim().parse().ok()?;
        Some(match background {
            7 | 15 => Variant::Light,
            0..=15 => Variant::Dark,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub variant: Variant,
    /// How many colours the palette was chosen for. Kept so a test can say
    /// which one it got.
    pub depth: Depth,
    palette: Palette,
}

impl Theme {
    pub const DARK: Theme = Theme {
        variant: Variant::Dark,
        depth: Depth::Indexed,
        palette: palette::DARK,
    };

    pub const LIGHT: Theme = Theme {
        variant: Variant::Light,
        depth: Depth::Indexed,
        palette: palette::LIGHT,
    };

    /// The palette for a variant at a colour depth.
    pub fn new(variant: Variant, depth: Depth) -> Theme {
        let palette = match depth {
            Depth::Mono => palette::MONO,
            Depth::Ansi16 => Palette::ansi16(variant),
            Depth::Indexed | Depth::TrueColor => Palette::for_variant(variant),
        };
        Theme {
            variant,
            depth,
            palette,
        }
    }

    /// What the user asked for, what the terminal said, and what it can render.
    pub fn resolve(pref: Pref, detected: Option<Variant>, caps: Caps) -> Theme {
        Theme::new(pref.resolve(detected), caps.color)
    }

    /// True when the palette has no colours to distinguish anything with, so
    /// emphasis has to come from bold and reverse instead.
    fn is_mono(&self) -> bool {
        self.depth == Depth::Mono
    }

    pub fn color(&self, role: Role) -> Color {
        let p = &self.palette;
        match role {
            Role::Accent => p.accent,
            Role::Text => p.text,
            Role::Muted => p.muted,
            Role::Dim => p.dim,
            Role::Done => p.done,
            Role::Wait => p.wait,
            Role::Warn => p.warn,
            Role::Err => p.err,
            Role::Edge => p.edge,
            Role::Model => p.model,
            Role::Priority => p.priority,
        }
    }

    pub fn style(&self, role: Role) -> Style {
        let style = Style::default().fg(self.color(role));
        if !self.is_mono() {
            return style;
        }
        // With one colour, the roles that mean "look at this" become bold and
        // the ones that mean "skip this" stay plain. It is a cruder signal than
        // a hue and it is the only one there is.
        match role {
            Role::Accent | Role::Done | Role::Warn | Role::Err => {
                style.add_modifier(Modifier::BOLD)
            }
            // A model is not a call to look, so not bold — but it has to stay
            // tellable from every other name, and italic is what is left.
            Role::Model => style.add_modifier(Modifier::ITALIC),
            // The one choice a person makes to be seen, so it is seen: bold
            // and underlined, which nothing else here is.
            Role::Priority => style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            _ => style,
        }
    }

    /// What a surface of our own is painted with — an overlay's inside, where
    /// nothing else has claimed the cell. The terminal's own background shows
    /// through: a TUI that paints its own is a TUI that fights every profile
    /// its user has ever set up.
    pub fn base(&self) -> Style {
        Style::default().fg(self.palette.text)
    }

    pub fn selected(&self) -> Style {
        // With no colours, reverse video is the selection bar — the same thing
        // every monochrome terminal has always used for it.
        if self.is_mono() {
            return Style::default().add_modifier(Modifier::REVERSED);
        }
        Style::default()
            .bg(self.palette.sel_bg)
            .fg(self.palette.sel_fg)
            .add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_choice_beats_whatever_was_detected() {
        assert_eq!(Pref::Light.resolve(Some(Variant::Dark)), Variant::Light);
        assert_eq!(Pref::Dark.resolve(Some(Variant::Light)), Variant::Dark);
    }

    #[test]
    fn auto_takes_the_detection_and_falls_back_to_dark() {
        assert_eq!(Pref::Auto.resolve(Some(Variant::Light)), Variant::Light);
        assert_eq!(Pref::Auto.resolve(None), Variant::Dark);
    }

    #[test]
    fn an_unrecognised_preference_is_auto_rather_than_an_error() {
        assert_eq!(Pref::named("lite"), Pref::Auto);
        assert_eq!(Pref::named(""), Pref::Auto);
    }

    #[test]
    fn a_background_is_judged_by_how_bright_it_looks() {
        assert_eq!(Variant::from_background(0, 0, 0), Variant::Dark);
        assert_eq!(Variant::from_background(255, 255, 255), Variant::Light);
        // Solarized light and dark, the two that are easy to get wrong:
        // neither is anywhere near black or white.
        assert_eq!(Variant::from_background(0xfd, 0xf6, 0xe3), Variant::Light);
        assert_eq!(Variant::from_background(0x00, 0x2b, 0x36), Variant::Dark);
        // Green is bright to the eye and to the formula; blue is not.
        assert_eq!(Variant::from_background(0, 255, 0), Variant::Light);
        assert_eq!(Variant::from_background(0, 0, 255), Variant::Dark);
    }

    #[test]
    fn colorfgbg_is_read_when_it_is_there_and_ignored_when_it_is_not() {
        assert_eq!(Variant::from_colorfgbg("0;15"), Some(Variant::Light));
        assert_eq!(Variant::from_colorfgbg("15;0"), Some(Variant::Dark));
        assert_eq!(
            Variant::from_colorfgbg("0;default;15"),
            Some(Variant::Light)
        );
        assert_eq!(Variant::from_colorfgbg(""), None);
        assert_eq!(Variant::from_colorfgbg("0;default"), None);
    }

    #[test]
    fn a_dim_role_is_not_the_same_colour_as_the_text_on_either_palette() {
        // The specific failure this guards: a light palette built by tweaking
        // the dark one until it compiles, where `dim` ends up equal to `text`
        // and a finished session looks exactly like a running one.
        for theme in [Theme::DARK, Theme::LIGHT] {
            assert_ne!(theme.color(Role::Dim), theme.color(Role::Text));
            assert_ne!(theme.color(Role::Err), theme.color(Role::Text));
        }
    }

    #[test]
    fn a_model_colour_is_never_one_a_state_or_the_text_already_means() {
        // The accent is left out at sixteen colours: light has no hue to spare
        // and shares it (see `LIGHT_16`). Everywhere else it is kept apart.
        let states = [Role::Text, Role::Done, Role::Wait, Role::Warn, Role::Err];
        for variant in [Variant::Dark, Variant::Light] {
            for depth in [Depth::Indexed, Depth::Ansi16] {
                let theme = Theme::new(variant, depth);
                let accent = (depth == Depth::Indexed).then_some(Role::Accent);
                for role in states.into_iter().chain(accent) {
                    assert_ne!(
                        theme.color(Role::Model),
                        theme.color(role),
                        "{role:?} on {variant:?} at {depth:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_sixteen_colour_palettes_keep_the_roles_that_have_to_differ_apart() {
        for variant in [Variant::Dark, Variant::Light] {
            let theme = Theme::new(variant, Depth::Ansi16);
            for role in [Role::Accent, Role::Done, Role::Warn, Role::Err] {
                assert_ne!(
                    theme.color(role),
                    theme.color(Role::Text),
                    "{role:?} must not be the ordinary foreground on {variant:?}"
                );
            }
        }
    }

    #[test]
    fn mono_says_everything_with_the_terminals_own_colour() {
        let theme = Theme::new(Variant::Dark, Depth::Mono);
        for role in [Role::Accent, Role::Text, Role::Dim, Role::Err] {
            assert_eq!(theme.color(role), Color::Reset);
        }
        // And leans on bold and reverse for what colour would have said.
        assert!(theme.style(Role::Err).add_modifier.contains(Modifier::BOLD));
        assert!(!theme.style(Role::Dim).add_modifier.contains(Modifier::BOLD));
        assert!(theme.selected().add_modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn truecolor_gets_the_indexed_palette_because_that_is_the_design() {
        assert_eq!(
            Theme::new(Variant::Dark, Depth::TrueColor).color(Role::Accent),
            Theme::DARK.color(Role::Accent)
        );
    }
}
