//! The conformance harness (L1 M1.6).
//!
//! Everything else in this crate is tested against bytes we wrote ourselves,
//! which proves the emulator agrees with our idea of a program. These are
//! recordings of real programs on both platforms, each with the screen it drew
//! written down beside it. The point is the swap: the emulator is a dependency
//! that breaks API every minor version and may one day be replaced outright,
//! and this is the only thing that would notice if a replacement drew Claude
//! Code's pane slightly differently.
//!
//! A fixture is `<name>.<cols>x<rows>.log`, raw bytes exactly as they arrived,
//! made by `cargo run -p wf-daemon --example record` on the platform in
//! question. Beside it, `<name>.<cols>x<rows>.screen`:
//! the size, the cursor, the modes, the numbering, the visible grid, the
//! scrollback, every run of non-default styling, what the screen wanted written
//! back to the child, and whether the child ever said it was busy.
//!
//! **Re-bless after a deliberate change** with `WORKFLOW_BLESS=1 cargo test -p
//! wf-screen --test conform`, and read the diff before committing it. A golden
//! nobody reads is a golden that records a bug.
//!
//! Beside both, `<name>.<cols>x<rows>.recipe`: how the recording was made and
//! **which version of which program it is a picture of** (T19). A fixture ages
//! the day that program's UI changes; the recipe is what stops it doing so
//! silently, and a recording without one is refused here.
//!
//! `fixtures/README.md` says where each recording came from and what is in it.

use std::path::{Path, PathBuf};

use wf_core::screen::{attr, color, Cell, Line};
use wf_screen::Screen;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Every recording, by name, in a stable order.
fn recordings() -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(fixtures())
        .expect("tests/fixtures should be readable")
        .filter_map(|entry| {
            let path = entry.expect("a directory entry").path();
            if path.extension()? != "log" {
                return None;
            }
            Some((path.file_stem()?.to_string_lossy().into_owned(), path))
        })
        .collect();
    found.sort();
    assert!(!found.is_empty(), "there should be fixtures to check");
    found
}

/// The size is in the name, so a recording cannot be replayed at a size it was
/// never made at — which would be a golden of nothing in particular.
fn size_of(stem: &str) -> (u16, u16) {
    let (_, size) = stem
        .rsplit_once('.')
        .unwrap_or_else(|| panic!("{stem} should be named <what>.<cols>x<rows>"));
    let (cols, rows) = size
        .split_once('x')
        .unwrap_or_else(|| panic!("{stem} should end in <cols>x<rows>"));
    (cols.parse().expect("columns"), rows.parse().expect("rows"))
}

/// Play a recording through a screen, `chunk` bytes at a time.
///
/// The chunk size is the point of the second test: a sequence split across two
/// reads from the PTY is the case a parser written as a search gets wrong, and
/// it happens for real whenever a burst is bigger than one read.
fn play(bytes: &[u8], (cols, rows): (u16, u16), chunk: usize) -> Screen {
    let mut screen = Screen::new(cols, rows);
    for part in bytes.chunks(chunk.max(1)) {
        screen.feed(part);
    }
    screen
}

#[test]
fn every_recording_still_draws_the_screen_it_drew() {
    let bless = std::env::var_os("WORKFLOW_BLESS").is_some();
    let mut wrong = Vec::new();
    for (stem, path) in recordings() {
        let bytes = std::fs::read(&path).expect("a recording");
        let mut screen = play(&bytes, size_of(&stem), usize::MAX);
        let drew = render(&mut screen);

        let golden = path.with_extension("screen");
        if bless {
            std::fs::write(&golden, drew.as_bytes()).expect("write the golden");
            continue;
        }
        let Ok(before) = std::fs::read_to_string(&golden) else {
            wrong.push(format!(
                "{stem}: no golden yet. WORKFLOW_BLESS=1 writes one; read it before committing it."
            ));
            continue;
        };
        // The file is checked out with whatever line endings git gave it.
        if before.replace("\r\n", "\n") != drew {
            wrong.push(format!("{stem}: {}", first_difference(&before, &drew)));
        }
    }
    assert!(
        wrong.is_empty(),
        "the screen these recordings draw has changed:\n  {}\n\nIf that was \
         meant, WORKFLOW_BLESS=1 rewrites the goldens — and the diff is the \
         thing to read.",
        wrong.join("\n  ")
    );
}

#[test]
fn a_recording_split_anywhere_draws_the_same_screen() {
    // One byte at a time is the worst case and the one a real PTY approaches
    // when a child writes a sequence in pieces. 997 is a prime near the
    // internal chunk size, so the splits land nowhere convenient.
    for (stem, path) in recordings() {
        let bytes = std::fs::read(&path).expect("a recording");
        let size = size_of(&stem);
        let whole = render(&mut play(&bytes, size, usize::MAX));
        for chunk in [1, 7, 997] {
            let piecemeal = render(&mut play(&bytes, size, chunk));
            assert_eq!(
                whole,
                piecemeal,
                "{stem} drew a different screen when fed {chunk} bytes at a time: {}",
                first_difference(&whole, &piecemeal)
            );
        }
    }
}

/// **Every recording says how it was made** (T19).
///
/// A fixture is a picture of one version of one program, and the day that
/// program's UI changes the picture stops representing anything. Nothing can
/// stop that; what this stops is it happening *silently*, by refusing a
/// recording that arrives without a `.recipe` saying what it is a picture of —
/// the program, its version, the machine, what was typed, and the day.
///
/// `unknown` is an accepted value, and for several of these it is the true
/// one. What is not accepted is a missing line, which is the difference
/// between "nobody knows" and "nobody said".
#[test]
fn every_recording_says_how_it_was_made() {
    // Everything a reader would otherwise have to guess at — plus `size`,
    // which is the one line that can be checked rather than believed, because
    // the file name says it too.
    const REQUIRED: &[&str] = &[
        "program", "version", "machine", "recorded", "size", "recorder", "ran",
    ];
    let mut wrong = Vec::new();
    for (stem, path) in recordings() {
        let recipe = path.with_extension("recipe");
        let Ok(body) = std::fs::read_to_string(&recipe) else {
            wrong.push(format!(
                "{stem}: no recipe. Write {} — what was recorded, from which \
                 version, on which machine, and what was typed.",
                recipe.file_name().expect("a name").to_string_lossy()
            ));
            continue;
        };
        let said = fields(&body);
        for key in REQUIRED {
            match said.iter().find(|(name, _)| name == key) {
                Some((_, value)) if !value.is_empty() => {}
                _ => wrong.push(format!("{stem}: the recipe does not say `{key}`")),
            }
        }
        // The one line that can be checked rather than taken on trust: a
        // recipe that disagrees with the name is describing another recording.
        let (cols, rows) = size_of(&stem);
        if let Some((_, said)) = said.iter().find(|(name, _)| name == "size") {
            let expected = format!("{cols}x{rows}");
            if said != &expected {
                wrong.push(format!(
                    "{stem}: the recipe says it was recorded at {said}, the name says {expected}"
                ));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "these recordings cannot say what they are a picture of:\n  {}",
        wrong.join("\n  ")
    );
}

/// `key = value` lines, comments and blank lines skipped. A key may repeat —
/// `send` and `note` both do — so this is a list rather than a map.
fn fields(body: &str) -> Vec<(String, String)> {
    body.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .collect()
}

/// The scroll region, written as bytes rather than recorded.
///
/// Thirty lines printed at the bottom row of a region, each one scrolling the
/// region up by one, with something outside it to show what stayed put.
fn scroll_region(top: u16, bottom: u16, above: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"\x1b[2J\x1b[H");
    bytes.extend_from_slice(above.as_bytes());
    bytes.extend_from_slice(format!("\x1b[{top};{bottom}r").as_bytes());
    for n in 1..=30 {
        bytes.extend_from_slice(format!("\x1b[{bottom};1Hinside {n}\r\n").as_bytes());
    }
    bytes.extend_from_slice(b"\x1b[10;1Hheld still");
    bytes
}

/// What is left in scrollback, as text, oldest first.
fn history_text(screen: &Screen) -> Vec<String> {
    let oldest = screen.history().oldest;
    let (_, lines) = screen.scrollback(oldest, usize::MAX);
    lines
        .iter()
        .map(|line| text(line).trim_end().to_string())
        .collect()
}

/// The case that broke nebula, and the reason this harness exists at all.
///
/// A program that keeps a fixed area at the bottom of the screen — Codex's
/// inline viewport, and every progress bar that stays put while output scrolls
/// past it — sets a scroll region **anchored at the top** and scrolls inside
/// it. A line leaving the top of that region has left the screen, so it
/// belongs in scrollback. `vt100` throws it away for any region at all, which
/// is why nebula had to vendor a patched fork, and the whole choice of
/// emulator here rests on this one not doing the same.
///
/// The region is rows 1..=8 of twelve. Thirty lines go in at the bottom of it,
/// so the first seven scrolls push the blank rows it started with and the rest
/// push `inside 1` onwards; the last eight stay on the screen.
#[test]
fn lines_scrolled_out_of_a_top_anchored_region_reach_scrollback() {
    let mut screen = play(&scroll_region(1, 8, ""), (40, 12), usize::MAX);

    let written: Vec<String> = history_text(&screen)
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect();
    let expected: Vec<String> = (1..=23).map(|n| format!("inside {n}")).collect();
    assert_eq!(
        written,
        expected,
        "lines scrolled out of a top-anchored region did not reach \
         scrollback, or did not arrive in order.\n{}",
        render(&mut screen)
    );

    // The rows below the region were never part of the scrolling.
    let screen_text: Vec<String> = screen
        .grid()
        .lines
        .iter()
        .map(|line| text(line).trim_end().to_string())
        .collect();
    assert_eq!(screen_text[9], "held still");
    assert_eq!(screen_text[6], "inside 30");
}

/// The other half of the rule, which a naive fix gets wrong.
///
/// When the region has a **top margin** — rows above it that stay put — a line
/// leaving the top of the region has not left the screen; it has been covered
/// up inside it. Putting those in scrollback would fill the history of every
/// program that scrolls a pane with lines the person never lost.
#[test]
fn lines_scrolled_out_of_a_region_with_a_top_margin_do_not() {
    let above = "\x1b[1;1Hkept 1\x1b[2;1Hkept 2";
    let mut screen = play(&scroll_region(3, 8, above), (40, 12), usize::MAX);

    assert!(
        history_text(&screen).iter().all(|line| line.is_empty()),
        "a region with a top margin scrolled lines into scrollback that never \
         left the screen.\n{}",
        render(&mut screen)
    );
    let screen_text: Vec<String> = screen
        .grid()
        .lines
        .iter()
        .map(|line| text(line).trim_end().to_string())
        .collect();
    assert_eq!(screen_text[0], "kept 1", "the rows above the region stayed");
    assert_eq!(screen_text[1], "kept 2");
}

/// Everything the golden holds, in a form a person can read and diff.
fn render(screen: &mut Screen) -> String {
    let grid = screen.grid();
    let mut out = String::new();
    out.push_str(&format!("size {}x{}\n", grid.cols, grid.rows));
    match grid.cursor {
        Some((col, row)) => out.push_str(&format!("cursor {col},{row}\n")),
        None => out.push_str("cursor hidden\n"),
    }
    let modes = grid.modes;
    out.push_str(&format!(
        "modes alt-screen={} app-cursor={} bracketed-paste={} mouse={:?}/{:?}\n",
        modes.alt_screen,
        modes.app_cursor,
        modes.bracketed_paste,
        modes.mouse.report,
        modes.mouse.encoding
    ));
    out.push_str(&format!(
        "history oldest={} top={} epoch={}\n",
        grid.history.oldest, grid.history.top, grid.history.epoch
    ));
    out.push_str(&format!(
        "progress {}\n",
        match screen.progress() {
            Some(true) => "busy",
            Some(false) => "idle",
            None => "never said",
        }
    ));
    out.push_str(&format!("replies {}\n", readable(&screen.take_replies())));

    out.push_str("\n--- screen ---\n");
    for line in &grid.lines {
        out.push_str(text(line).trim_end());
        out.push('\n');
    }

    let (_, back) = screen.scrollback(grid.history.oldest, usize::MAX);
    out.push_str("\n--- scrollback ---\n");
    for line in &back {
        out.push_str(text(line).trim_end());
        out.push('\n');
    }

    out.push_str("\n--- styles ---\n");
    for (where_, lines) in [("back", &back), ("screen", &grid.lines)] {
        for (row, line) in lines.iter().enumerate() {
            for run in runs(line) {
                out.push_str(&format!("{where_} {row} {run}\n"));
            }
        }
    }
    out
}

fn text(line: &Line) -> String {
    let mut out = String::new();
    for cell in &line.0 {
        // The right half of a wide character holds nothing; writing it too
        // would put a space inside every wide glyph.
        if cell.1 == 0 {
            continue;
        }
        out.push(cell.0);
        out.extend(cell.5.iter());
    }
    out
}

/// Runs of cells sharing a style, skipping the plain ones. Without this the
/// golden would be text only, and a change that drew Claude Code's pane in the
/// wrong colours would pass it.
fn runs(line: &Line) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    while start < line.0.len() {
        let style = style_of(&line.0[start]);
        let mut end = start + 1;
        while end < line.0.len() && style_of(&line.0[end]) == style {
            end += 1;
        }
        if !style.is_empty() {
            out.push(format!("{start}..{} {style}", end - 1));
        }
        start = end;
    }
    out
}

/// A cell's style as one string, empty when there is nothing to say.
fn style_of(cell: &Cell) -> String {
    let mut parts = Vec::new();
    if cell.3 != color::DEFAULT {
        parts.push(format!("fg={}", colour(cell.3)));
    }
    if cell.4 != color::DEFAULT {
        parts.push(format!("bg={}", colour(cell.4)));
    }
    for (bit, name) in [
        (attr::BOLD, "bold"),
        (attr::DIM, "dim"),
        (attr::ITALIC, "italic"),
        (attr::UNDERLINE, "underline"),
        (attr::REVERSE, "reverse"),
        (attr::STRIKE, "strike"),
        (attr::HIDDEN, "hidden"),
    ] {
        if cell.2 & bit != 0 {
            parts.push(name.to_string());
        }
    }
    parts.join(" ")
}

fn colour(value: u32) -> String {
    match color::decode(value) {
        color::Decoded::Default => "default".to_string(),
        color::Decoded::Indexed(i) => format!("idx{i}"),
        color::Decoded::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
    }
}

/// Bytes with no escape left in them, so a golden is a text file.
fn readable(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "none".to_string();
    }
    let mut out = String::new();
    for &byte in bytes {
        match byte {
            0x1b => out.push_str("<ESC>"),
            b' '..=b'~' => out.push(byte as char),
            other => out.push_str(&format!("<{other:02x}>")),
        }
    }
    out
}

/// The first line that differs, with its number — a whole-screen diff in an
/// assertion message is unreadable.
fn first_difference(before: &str, after: &str) -> String {
    let before = before.replace("\r\n", "\n");
    for (n, (was, now)) in before.lines().zip(after.lines()).enumerate() {
        if was != now {
            return format!("line {}: was {was:?}, now {now:?}", n + 1);
        }
    }
    format!(
        "same for {} lines, then {} lines became {}",
        before.lines().count().min(after.lines().count()),
        before.lines().count(),
        after.lines().count()
    )
}
