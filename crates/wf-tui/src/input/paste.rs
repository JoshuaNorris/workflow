//! Telling a paste from typing, when the terminal will not say (X4).
//!
//! On Windows crossterm never parses bracketed paste, so a paste arrives as one
//! key event per character and an Enter per newline — and an agent that sees
//! Enter submits. This watches the keys on their way in and, when a run of
//! plain characters arrives faster than anyone types, hands it on as one paste
//! instead.
//!
//! The rule is a heuristic, and knows it: a run of at least [`MIN_RUN`] text
//! keys, each within [`GAP`] of the last. A paste lands in the console's input
//! buffer all at once, so its keys are read back to back; fast typing is still
//! tens of milliseconds apart, and key auto-repeat about thirty. What it cannot
//! do is tell a paste of two characters from two keys typed together — those go
//! through as keys, which for two characters with no newline is harmless.
//!
//! Pure and clock-free: the caller says what time it is, so the tests can too.

use std::time::{Duration, Instant};

use super::{Key, KeyChord};

/// Longest wait between two keys of the same paste.
pub const GAP: Duration = Duration::from_millis(5);

/// Shortest run that counts as a paste. Three keys is the smallest paste that
/// can do harm — two characters and a newline submits after the first line —
/// and no hand lands three keys inside two gaps of five milliseconds.
pub const MIN_RUN: usize = 3;

/// What the keyboard said, once runs have been decided.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Input {
    Key(KeyChord),
    Paste(String),
}

#[derive(Default)]
pub struct Coalescer {
    held: Vec<KeyChord>,
    last: Option<Instant>,
}

impl Coalescer {
    pub fn new() -> Coalescer {
        Coalescer::default()
    }

    /// One key, arriving at `now`. Returns whatever is now decided — possibly
    /// nothing, while a run is still open.
    pub fn push(&mut self, chord: KeyChord, now: Instant) -> Vec<Input> {
        let mut out = Vec::new();
        if self.expired(now) {
            out.extend(self.flush());
        }
        if text(chord).is_none() {
            // A chord no paste contains — an arrow, a Ctrl letter, the hatch —
            // closes the run and goes straight through behind it.
            out.extend(self.flush());
            out.push(Input::Key(chord));
            return out;
        }
        self.held.push(chord);
        self.last = Some(now);
        out
    }

    /// When the open run is decided if nothing else arrives. The caller waits
    /// for input until then, and calls [`flush`](Coalescer::flush) if none came.
    pub fn deadline(&self) -> Option<Instant> {
        self.last.filter(|_| !self.held.is_empty()).map(|t| t + GAP)
    }

    /// Decide the open run now: a paste if it is long enough, otherwise the keys
    /// it held, in order.
    pub fn flush(&mut self) -> Vec<Input> {
        self.last = None;
        let held = std::mem::take(&mut self.held);
        if held.len() >= MIN_RUN {
            let pasted = held.iter().filter_map(|&c| text(c)).collect();
            return vec![Input::Paste(pasted)];
        }
        held.into_iter().map(Input::Key).collect()
    }

    fn expired(&self, now: Instant) -> bool {
        self.deadline().is_some_and(|due| now > due)
    }
}

/// The character a key contributes to a paste, if it can be part of one.
fn text(chord: KeyChord) -> Option<char> {
    if chord.mods.ctrl || chord.mods.alt {
        return None;
    }
    match chord.key {
        Key::Char(c) => Some(c),
        Key::Enter => Some('\n'),
        Key::Tab if !chord.mods.shift => Some('\t'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(keys: &[(KeyChord, u64)]) -> Vec<Input> {
        let start = Instant::now();
        let mut c = Coalescer::new();
        let mut out = Vec::new();
        for &(key, ms) in keys {
            out.extend(c.push(key, start + Duration::from_millis(ms)));
        }
        out.extend(c.flush());
        out
    }

    fn chars(s: &str, every_ms: u64) -> Vec<(KeyChord, u64)> {
        s.chars()
            .enumerate()
            .map(|(i, c)| {
                let key = if c == '\n' {
                    KeyChord::plain(Key::Enter)
                } else {
                    KeyChord::char(c)
                };
                (key, i as u64 * every_ms)
            })
            .collect()
    }

    #[test]
    fn a_burst_with_newlines_is_one_paste() {
        let out = run(&chars("one\ntwo\nthree", 0));
        assert_eq!(out, vec![Input::Paste("one\ntwo\nthree".into())]);
    }

    #[test]
    fn typing_goes_through_as_keys() {
        let out = run(&chars("ls\n", 40));
        assert_eq!(
            out,
            vec![
                Input::Key(KeyChord::char('l')),
                Input::Key(KeyChord::char('s')),
                Input::Key(KeyChord::plain(Key::Enter)),
            ]
        );
    }

    #[test]
    fn the_smallest_harmful_paste_is_caught() {
        let out = run(&chars("a\nb", 0));
        assert_eq!(out, vec![Input::Paste("a\nb".into())]);
    }

    #[test]
    fn a_short_burst_is_still_keys() {
        let out = run(&chars("ab", 0));
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|i| matches!(i, Input::Key(_))));
    }

    #[test]
    fn a_non_text_key_ends_the_run_and_follows_it() {
        let mut keys = chars("hello", 0);
        keys.push((KeyChord::plain(Key::Up), 0));
        let out = run(&keys);
        assert_eq!(
            out,
            vec![
                Input::Paste("hello".into()),
                Input::Key(KeyChord::plain(Key::Up)),
            ]
        );
    }

    #[test]
    fn a_pause_splits_a_paste_from_what_is_typed_after_it() {
        let mut keys = chars("pasted", 0);
        keys.push((KeyChord::char('x'), 200));
        let out = run(&keys);
        assert_eq!(
            out,
            vec![
                Input::Paste("pasted".into()),
                Input::Key(KeyChord::char('x')),
            ]
        );
    }

    #[test]
    fn the_deadline_is_one_gap_after_the_last_key() {
        let mut c = Coalescer::new();
        assert_eq!(c.deadline(), None);
        let t = Instant::now();
        c.push(KeyChord::char('a'), t);
        assert_eq!(c.deadline(), Some(t + GAP));
        c.flush();
        assert_eq!(c.deadline(), None);
    }
}
