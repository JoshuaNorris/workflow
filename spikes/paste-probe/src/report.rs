//! What both probes print: every input event as it arrives, then a verdict.

use std::io::Write;

#[derive(Default)]
pub struct Report {
    keys: usize,
    enters: usize,
    pastes: Vec<String>,
}

impl Report {
    pub fn key(&mut self, out: &mut impl Write, what: &str, is_enter: bool) {
        self.keys += 1;
        if is_enter {
            self.enters += 1;
        }
        let _ = write!(out, "key {what}\r\n");
    }

    pub fn paste(&mut self, out: &mut impl Write, text: String) {
        let _ = write!(out, "PASTE {} chars: {:?}\r\n", text.chars().count(), text);
        self.pastes.push(text);
    }

    pub fn verdict(&self, out: &mut impl Write, library: &str) {
        let _ = write!(out, "\r\n---- {library}\r\n");
        let _ = write!(
            out,
            "paste events: {}   key events: {}   of which Enter: {}\r\n",
            self.pastes.len(),
            self.keys,
            self.enters
        );
        let verdict = if !self.pastes.is_empty() {
            "REAL PASTE: the terminal marked it and the library saw the markers."
        } else if self.enters > 0 {
            "NO PASTE: it arrived as typing, one Enter per line. An agent would submit after line one."
        } else {
            "NOTHING CONCLUSIVE: no paste and no Enter. Paste something with at least two lines."
        };
        let _ = write!(out, "{verdict}\r\n");
    }
}

pub const INSTRUCTIONS: &str = "\
Paste probe. Copy two or three lines of text, paste them here, then press Ctrl+Q.\r\n\
(Nothing you paste is run. Ctrl+Q ends it; so does 30 seconds.)\r\n\r\n";
