//! The library the app uses today, set up exactly as the app sets it up on
//! Windows — plus bracketed paste switched on, to show what that buys here.

#[path = "../report.rs"]
mod report;

use std::io::{self, Write};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::{execute, terminal};

fn main() -> io::Result<()> {
    let mut out = io::stdout();
    terminal::enable_raw_mode()?;
    execute!(out, EnableBracketedPaste)?;
    write!(out, "{}", report::INSTRUCTIONS)?;
    out.flush()?;

    let mut report = report::Report::default();
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match event::read()? {
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if k.code == KeyCode::Char('q') && k.modifiers.contains(KeyModifiers::CONTROL)
                    || k.code == KeyCode::Char('\u{11}')
                {
                    break;
                }
                let what = format!("{:?} {:?}", k.code, k.modifiers);
                report.key(&mut out, &what, k.code == KeyCode::Enter);
            }
            Event::Paste(text) => report.paste(&mut out, text),
            _ => {}
        }
        out.flush()?;
    }

    report.verdict(&mut out, "crossterm 0.29 (what the app uses)");
    execute!(out, DisableBracketedPaste)?;
    terminal::disable_raw_mode()?;
    Ok(())
}
