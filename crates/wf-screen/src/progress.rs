//! The progress signal, scanned out of the byte stream.
//!
//! `OSC 9;4;<state>;<percent>` is how a program tells the terminal it is busy —
//! Windows Terminal draws it in the taskbar. Layer 4 wants it for one reason:
//! **it would be the only word anyone gets when a person presses Esc to cancel
//! a turn.** No hook fires there at all, so without this a cancelled turn
//! leaves a yellow dot that never goes out.
//!
//! **Claude Code does not emit one** (T11, 2026-09-24). A recorded session of
//! v2.1.281 under our own PTY — kept as `tests/fixtures/claude-code.120x30.log`
//! — contains no `OSC 9` of any kind, and the sequence is nowhere in the CLI's
//! binary either, so this is not a terminal it declined to send it to. **So
//! cancel detection, today, quietly does nothing, and the symptom is precisely
//! the stuck yellow dot it was written to prevent.** No hook fires on Esc
//! either, which was checked at the same time. What stands in for both is
//! **T18**, decided and built: a session marked as working whose screen has
//! shown nothing for a minute says it has gone quiet. A guess, where this is a
//! report.
//!
//! **That absence is a fact about one build**, and it is recorded as one in
//! `crates/wf-agent/src/known/findings.rs` along with everything else this
//! app believes about the CLI, and what a person sees if any of it has
//! changed (T22). Named by path rather than linked, because Layer 1 does not
//! depend on Layer 4 and must not start.
//!
//! The scanner stays regardless. It is correct, it costs a byte comparison per
//! byte, and the moment any harness does emit progress it works — which is more
//! than can be said for the alternatives, all of which need something to watch.
//!
//! This is the typed event Layer 4 asked Layer 1 for, and the reason it is
//! *here* rather than there: Layer 4 never reads a screen. It is handed
//! `busy: bool`, and what a grid looks like remains none of its business.
//!
//! The emulator is no help — `alacritty_terminal` drops OSC sequences it does
//! not know, without telling anyone — so the bytes are scanned on the way past.
//! A state machine rather than a search, because a sequence can be split across
//! two reads from the PTY, which is the case a search over one chunk gets
//! wrong.

/// The longest OSC payload worth keeping. A hyperlink or a long title will run
/// past it; abandoning those costs nothing, since the only sequence read here
/// is a dozen bytes long.
const LONGEST: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Scan {
    /// Ordinary bytes.
    #[default]
    Text,
    /// An escape, waiting to see whether an OSC follows.
    Esc,
    /// Inside an OSC payload.
    Osc,
    /// Inside an OSC payload, having just seen an escape — the first half of a
    /// string terminator.
    OscEsc,
}

#[derive(Default)]
pub struct Progress {
    scan: Scan,
    payload: Vec<u8>,
    /// The last thing a complete sequence said, until someone takes it.
    busy: Option<bool>,
}

impl Progress {
    /// The same bytes the emulator is fed.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.byte(byte);
        }
    }

    /// What the child last said about being busy, if it has said anything since
    /// this was last asked.
    pub fn take(&mut self) -> Option<bool> {
        self.busy.take()
    }

    fn byte(&mut self, byte: u8) {
        const ESC: u8 = 0x1b;
        const BEL: u8 = 0x07;
        match self.scan {
            Scan::Text if byte == ESC => self.scan = Scan::Esc,
            Scan::Text => {}
            Scan::Esc if byte == b']' => {
                self.scan = Scan::Osc;
                self.payload.clear();
            }
            // A second escape: the first one led nowhere, and this one may
            // still lead somewhere. Dropping back to text here would eat the
            // start of the very sequence we are looking for.
            Scan::Esc if byte == ESC => {}
            // Any other escape sequence: not ours, and its own parser's
            // problem. Back to text, and the byte is not consumed further.
            Scan::Esc => self.scan = Scan::Text,
            Scan::Osc | Scan::OscEsc if byte == BEL => self.done(),
            // `ESC \` — the other terminator, and the one a careful program
            // uses. An escape inside the payload is the first half of it.
            Scan::Osc if byte == ESC => self.scan = Scan::OscEsc,
            Scan::OscEsc if byte == b'\\' => self.done(),
            Scan::Osc | Scan::OscEsc => {
                // An escape that turned out not to terminate anything is part
                // of the payload after all.
                if self.scan == Scan::OscEsc {
                    self.payload.push(ESC);
                    self.scan = Scan::Osc;
                }
                self.payload.push(byte);
                if self.payload.len() > LONGEST {
                    self.scan = Scan::Text;
                    self.payload.clear();
                }
            }
        }
    }

    /// A complete OSC payload. Only one of them means anything here.
    fn done(&mut self) {
        self.scan = Scan::Text;
        let payload = String::from_utf8_lossy(&self.payload);
        let mut fields = payload.split(';');
        if fields.next() != Some("9") || fields.next() != Some("4") {
            self.payload.clear();
            return;
        }
        // `0` removes the indicator; every other state — normal, error,
        // indeterminate, warning — is a program saying it is still at work.
        let state = fields.next().unwrap_or("0").trim();
        self.busy = Some(state != "0" && !state.is_empty());
        self.payload.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(chunks: &[&[u8]]) -> Option<bool> {
        let mut progress = Progress::default();
        for chunk in chunks {
            progress.feed(chunk);
        }
        progress.take()
    }

    #[test]
    fn busy_and_idle_are_told_apart() {
        assert_eq!(read(&[b"\x1b]9;4;1;0\x07"]), Some(true));
        assert_eq!(read(&[b"\x1b]9;4;3;0\x07"]), Some(true));
        assert_eq!(read(&[b"\x1b]9;4;0;0\x07"]), Some(false));
    }

    #[test]
    fn either_terminator_ends_it() {
        assert_eq!(read(&[b"\x1b]9;4;1;40\x1b\\"]), Some(true));
        assert_eq!(read(&[b"\x1b]9;4;0\x07"]), Some(false));
    }

    #[test]
    fn a_sequence_split_across_two_reads_still_arrives() {
        // The case a search over one chunk gets wrong, and the reason this is a
        // state machine.
        assert_eq!(read(&[b"\x1b]9;", b"4;1;0\x07"]), Some(true));
        assert_eq!(read(&[b"\x1b", b"]", b"9", b";4;0;0\x07"]), Some(false));
    }

    #[test]
    fn an_escape_that_led_nowhere_does_not_eat_the_next_one() {
        assert_eq!(read(&[b"\x1b\x1b]9;4;1;0\x07"]), Some(true));
        assert_eq!(read(&[b"\x1bX\x1b]9;4;0;0\x07"]), Some(false));
    }

    #[test]
    fn the_last_word_is_the_one_that_counts() {
        assert_eq!(
            read(&[b"\x1b]9;4;1;0\x07 working \x1b]9;4;0;0\x07"]),
            Some(false)
        );
    }

    #[test]
    fn nothing_is_said_when_nothing_was_said() {
        assert_eq!(read(&[b"just some output\r\n"]), None);
        // A title, a hyperlink, another OSC entirely: not ours.
        assert_eq!(read(&[b"\x1b]0;a window title\x07"]), None);
        assert_eq!(read(&[b"\x1b]8;;https://example.com/9;4;1\x07"]), None);
        // A CSI is not an OSC.
        assert_eq!(read(&[b"\x1b[2J\x1b[H"]), None);
    }

    #[test]
    fn an_endless_payload_does_not_grow_for_ever() {
        let mut progress = Progress::default();
        progress.feed(b"\x1b]0;");
        progress.feed(&vec![b'x'; 10_000]);
        assert!(progress.payload.len() <= LONGEST + 1);
        // And the scanner still works afterwards.
        progress.feed(b"\x07\x1b]9;4;1;0\x07");
        assert_eq!(progress.take(), Some(true));
    }

    #[test]
    fn taking_it_twice_answers_once() {
        let mut progress = Progress::default();
        progress.feed(b"\x1b]9;4;1;0\x07");
        assert_eq!(progress.take(), Some(true));
        assert_eq!(progress.take(), None);
    }
}
