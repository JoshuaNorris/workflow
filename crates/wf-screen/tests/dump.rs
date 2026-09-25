//! The dumper's round trip, against the recordings (L1 M1.3).
//!
//! `dump`'s unit tests in `src/dump.rs` are written against bytes we wrote
//! ourselves, which proves the dumper agrees with our idea of a screen. These
//! are the screens real programs actually drew — the same fixtures M1.6
//! records — played, dumped, and played again into a fresh emulator, with the
//! two screens compared cell for cell.
//!
//! That is a stronger test of the **emulator** than of the dumper, which is
//! the point of running it at all while the dumper has no caller: a screen
//! that cannot be written back out is a screen the emulator is holding
//! something unrepresentable in, and the emulator has callers everywhere.
//!
//! The one field held aside is `History`. A `Grid` is the visible screen, so a
//! dump has no scrollback to replay and the numbering comes back at zero; see
//! `dump`'s own documentation for the full list of what it does not carry.

use std::path::{Path, PathBuf};

use wf_core::screen::{Grid, History};
use wf_screen::{dump, Screen};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Every recording, by name, in a stable order. The size is in the file name,
/// for the reason `conform.rs` gives: a recording replayed at a size it was
/// never made at is a screen of nothing in particular.
fn recordings() -> Vec<(String, (u16, u16), PathBuf)> {
    let mut found: Vec<(String, (u16, u16), PathBuf)> = std::fs::read_dir(fixtures())
        .expect("tests/fixtures should be readable")
        .filter_map(|entry| {
            let path = entry.expect("a directory entry").path();
            if path.extension()? != "log" {
                return None;
            }
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            let (_, size) = stem.rsplit_once('.')?;
            let (cols, rows) = size.split_once('x')?;
            let size = (cols.parse().ok()?, rows.parse().ok()?);
            Some((stem, size, path))
        })
        .collect();
    found.sort();
    assert!(found.len() > 1, "more than one recording to round-trip");
    found
}

fn played(bytes: &[u8], (cols, rows): (u16, u16)) -> Grid {
    let mut screen = Screen::new(cols, rows);
    screen.feed(bytes);
    screen.grid()
}

/// The first thing that differs between two grids, in words — a whole screen
/// printed twice is not something anyone reads.
fn difference(before: &Grid, after: &Grid) -> Option<String> {
    if (before.cols, before.rows) != (after.cols, after.rows) {
        return Some(format!(
            "size {}x{} became {}x{}",
            before.cols, before.rows, after.cols, after.rows
        ));
    }
    if before.cursor != after.cursor {
        return Some(format!(
            "cursor {:?} became {:?}",
            before.cursor, after.cursor
        ));
    }
    if before.modes != after.modes {
        return Some(format!("modes {:?} became {:?}", before.modes, after.modes));
    }
    for (row, (was, now)) in before.lines.iter().zip(&after.lines).enumerate() {
        let Some(col) = was.0.iter().zip(&now.0).position(|(a, b)| a != b) else {
            continue;
        };
        return Some(format!(
            "row {row} column {col}: {:?} became {:?}",
            was.0[col], now.0[col]
        ));
    }
    None
}

#[test]
fn every_recording_survives_a_dump_and_a_replay() {
    for (stem, size, path) in recordings() {
        let bytes = std::fs::read(&path).expect("a recording");
        let mut before = played(&bytes, size);
        let mut after = played(&dump(&before), size);

        // The one field a dump cannot carry, set aside deliberately rather
        // than by a comparison that quietly looks at less than it says.
        assert_eq!(after.history, History::default(), "{stem}: no numbering");
        before.history = History::default();
        after.history = History::default();

        assert_eq!(
            difference(&before, &after),
            None,
            "{stem} did not survive the round trip"
        );
        assert_eq!(before, after, "{stem}");
    }
}

#[test]
fn a_dump_split_anywhere_replays_the_same_screen() {
    // The chunking case `conform.rs` makes for recordings, made for dumps: a
    // dump is written in one piece here, but R2 would hand it to a PTY, which
    // would deliver it in whatever sized reads it felt like.
    for (stem, size, path) in recordings() {
        let bytes = std::fs::read(&path).expect("a recording");
        let dumped = dump(&played(&bytes, size));
        let whole = played(&dumped, size);
        for chunk in [1, 7, 997] {
            let mut screen = Screen::new(size.0, size.1);
            for part in dumped.chunks(chunk) {
                screen.feed(part);
            }
            let piecemeal = screen.grid();
            assert_eq!(
                difference(&whole, &piecemeal),
                None,
                "{stem} drew a different screen when its dump arrived {chunk} bytes at a time"
            );
        }
    }
}
