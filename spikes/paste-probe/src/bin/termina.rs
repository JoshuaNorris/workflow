//! The named alternative (D1): termina, reading VT input on Windows.

#[path = "../report.rs"]
mod report;

use std::io::{self, Write};
use std::time::{Duration, Instant};

use termina::escape::csi::{Csi, DecPrivateMode, DecPrivateModeCode, Mode};
use termina::event::{KeyCode, KeyEventKind, Modifiers};
use termina::{Event, PlatformTerminal, Terminal};

fn paste_mode(on: bool) -> Csi {
    let mode = DecPrivateMode::Code(DecPrivateModeCode::BracketedPaste);
    Csi::Mode(if on {
        Mode::SetDecPrivateMode(mode)
    } else {
        Mode::ResetDecPrivateMode(mode)
    })
}

fn main() -> io::Result<()> {
    let mut terminal = PlatformTerminal::new()?;
    terminal.enter_raw_mode()?;
    write!(terminal, "{}{}", paste_mode(true), report::INSTRUCTIONS)?;
    terminal.flush()?;

    let mut report = report::Report::default();
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        if !terminal.poll(|e| !e.is_escape(), Some(Duration::from_millis(100)))? {
            continue;
        }
        let mut line = Vec::new();
        match terminal.read(|e| !e.is_escape())? {
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if k.code == KeyCode::Char('q') && k.modifiers.contains(Modifiers::CONTROL) {
                    break;
                }
                let what = format!("{:?} {:?}", k.code, k.modifiers);
                report.key(&mut line, &what, k.code == KeyCode::Enter);
            }
            Event::Paste(text) => report.paste(&mut line, text),
            _ => {}
        }
        terminal.write_all(&line)?;
        terminal.flush()?;
    }

    let mut line = Vec::new();
    report.verdict(&mut line, "termina 0.4 (the alternative)");
    terminal.write_all(&line)?;
    write!(terminal, "{}", paste_mode(false))?;
    terminal.flush()?;
    Ok(())
}
