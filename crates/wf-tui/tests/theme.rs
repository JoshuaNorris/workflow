//! The palettes, as the app actually draws them.
//!
//! The rules themselves are unit-tested beside them in `theme/`. What this file
//! adds is the part no pure function can check: that a whole frame drawn with
//! each of them is still legible — every colour on it is one the terminal can
//! render, and nothing that has to stand out has quietly become the same as the
//! text around it.
//!
//! The ASCII half is the other side of the same question. A terminal with a
//! raster font draws `●` as a box, so every glyph the app chooses has an ASCII
//! twin, and the only way to know they are all reachable is to draw a frame
//! with unicode switched off and look for the ones that are not.

mod harness;

use harness::App;

use ratatui::style::Color;

use wf_tui::theme::{Caps, Depth, Role, Theme, Variant};
use wf_tui::{Key, Model};

fn app_with(theme: Theme, caps: Caps) -> App {
    App::with_model(Model::new(wf_tui::sample::tree(), theme, caps), 90, 30)
}

/// Every distinct foreground the frame used.
fn colours(app: &App) -> Vec<Color> {
    let mut seen = Vec::new();
    for y in 0..app.height() {
        for x in 0..app.width() {
            let fg = app.cell(x, y).fg;
            if !seen.contains(&fg) {
                seen.push(fg);
            }
        }
    }
    seen
}

#[test]
fn a_sixteen_colour_terminal_is_sent_no_indexed_colours() {
    // The failure this catches: an indexed grey reaching a terminal that has
    // sixteen colours, where it lands on the wrong one or is dropped.
    for variant in [Variant::Dark, Variant::Light] {
        let app = app_with(Theme::new(variant, Depth::Ansi16), Caps::ASCII);
        for colour in colours(&app) {
            assert!(
                !matches!(colour, Color::Indexed(_) | Color::Rgb(..)),
                "{colour:?} on the {variant:?} sixteen-colour palette"
            );
        }
    }
}

#[test]
fn a_monochrome_terminal_is_sent_no_colours_at_all() {
    let app = app_with(Theme::new(Variant::Dark, Depth::Mono), Caps::ASCII);
    for colour in colours(&app) {
        assert_eq!(colour, Color::Reset, "NO_COLOR means no colour");
    }
}

#[test]
fn a_monochrome_frame_still_marks_the_selection() {
    // With nothing but the terminal's own two colours, reverse video is the
    // only way to say "this row" — and a list with no visible cursor is not a
    // list you can use.
    let app = app_with(Theme::new(Variant::Dark, Depth::Mono), Caps::ASCII);
    let (x, y) = app.find("workflow");
    assert!(
        app.cell(x, y)
            .modifier
            .contains(ratatui::style::Modifier::REVERSED),
        "the selected row should be reversed:\n{}",
        app.dump()
    );
}

#[test]
fn a_light_terminal_does_not_draw_the_dark_palette() {
    let dark = colours(&app_with(Theme::DARK, Caps::ASCII));
    let light = colours(&app_with(Theme::LIGHT, Caps::ASCII));
    assert_ne!(dark, light, "the two palettes must actually differ");
}

#[test]
fn every_status_dot_stays_distinguishable_on_every_palette() {
    // `needs you` and `done, seen` mean opposite things. If a palette renders
    // them the same colour, the dot has stopped carrying information — and the
    // sixteen-colour palettes are exactly where that happens by accident.
    for depth in [Depth::Indexed, Depth::Ansi16] {
        for variant in [Variant::Dark, Variant::Light] {
            let theme = Theme::new(variant, depth);
            assert_ne!(
                theme.color(Role::Err),
                theme.color(Role::Muted),
                "urgent and finished look the same at {depth:?} on {variant:?}"
            );
            assert_ne!(
                theme.color(Role::Accent),
                theme.color(Role::Err),
                "running and blocked look the same at {depth:?} on {variant:?}"
            );
        }
    }
}

#[test]
fn nothing_on_an_ascii_frame_needs_a_font_conhost_does_not_have() {
    // The whole screen, in ASCII mode, including the two overlays — which are
    // the newest chrome and so the likeliest to have grown a glyph nobody
    // thought about.
    let mut app = app_with(Theme::DARK, Caps::ASCII);
    app.feed(&[Key::Char('?')]);
    assert_ascii(&app);

    app.feed(&[Key::Esc]);
    app.feed(&[Key::Char('/')]);
    assert_ascii(&app);
}

#[test]
fn the_unicode_frame_is_the_one_that_uses_the_nicer_glyphs() {
    // The other half: proof the ASCII frame above is a fallback rather than
    // the only thing the app can draw.
    let app = app_with(Theme::DARK, Caps::UNICODE);
    assert!(
        !app.dump().is_ascii(),
        "a unicode terminal should get the unicode glyphs:\n{}",
        app.dump()
    );
}

fn assert_ascii(app: &App) {
    for (row, line) in app.screen().iter().enumerate() {
        if let Some(c) = line.chars().find(|c| !c.is_ascii()) {
            panic!(
                "row {row} needs {c:?}, which conhost draws as a box:\n{}",
                app.dump()
            );
        }
    }
}
