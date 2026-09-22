//! M3.0 — the first thing on screen.
//!
//! A bordered box showing the terminal size and a running clock, quitting on `q`.
//! Its real job is to prove the toolchain end to end and to get the terminal
//! teardown right before anything else is built on top: the panic hook is
//! installed *first*, so a panic can never leave the shell in raw mode.
//!
//! `crossterm` is named here and nowhere else in the crate (see plan D1) — the
//! adapter rule that keeps a later `termina` evaluation a spike, not a rewrite.

use std::io;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::{DefaultTerminal, Frame};

/// One token back every 16ms is the eventual frame pacer (D2); for now a plain
/// tick is enough to keep the clock moving on an idle terminal.
const TICK: Duration = Duration::from_millis(100);

fn main() -> io::Result<()> {
    install_panic_hook();
    let terminal = ratatui::init();
    let result = run(terminal);
    ratatui::restore();
    result
}

/// Restore the terminal before the default hook prints the panic message.
///
/// Without this, a panic in raw mode leaves the shell unusable — and during
/// development you will hit it repeatedly.
fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        ratatui::restore();
        previous(info);
    }));
}

fn run(mut terminal: DefaultTerminal) -> io::Result<()> {
    let started = Instant::now();
    loop {
        terminal.draw(|frame| view(frame, started.elapsed()))?;

        // A resize needs no handling: it falls through to the next draw, which
        // reads the new size from the backend.
        if event::poll(TICK)? {
            if let Event::Key(key) = event::read()? {
                // Windows emits Release for every key; without this filter every
                // keypress fires twice (plan: Windows traps).
                let quit = matches!(key.code, KeyCode::Char('q') | KeyCode::Esc);
                if key.kind == KeyEventKind::Press && quit {
                    return Ok(());
                }
            }
        }
    }
}

fn view(frame: &mut Frame, elapsed: Duration) {
    let area = frame.area();
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" Workflow — M3.0 ");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let [size_line, clock_line, _gap, hint_line] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(inner);

    frame.render_widget(
        Paragraph::new(field(
            "terminal",
            format!("{} x {}", area.width, area.height),
        )),
        size_line,
    );
    frame.render_widget(
        Paragraph::new(field("running", format_clock(elapsed))),
        clock_line,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "q or Esc to quit",
            Style::default().add_modifier(Modifier::DIM),
        ))),
        hint_line,
    );
}

fn field<'a>(label: &'a str, value: String) -> Line<'a> {
    Line::from(vec![
        Span::styled(
            format!("{label:<9}"),
            Style::default().add_modifier(Modifier::DIM),
        ),
        Span::styled(value, Style::default().add_modifier(Modifier::BOLD)),
    ])
}

fn format_clock(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    let tenths = elapsed.subsec_millis() / 100;
    format!("{:02}:{:02}.{}", secs / 60, secs % 60, tenths)
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    use super::*;

    #[test]
    fn clock_rolls_over_into_minutes() {
        assert_eq!(format_clock(Duration::from_millis(0)), "00:00.0");
        assert_eq!(format_clock(Duration::from_millis(9_500)), "00:09.5");
        assert_eq!(format_clock(Duration::from_secs(61)), "01:01.0");
    }

    #[test]
    fn view_reports_the_terminal_size_and_the_clock() {
        let mut terminal = Terminal::new(TestBackend::new(40, 8)).unwrap();
        terminal
            .draw(|frame| view(frame, Duration::from_millis(3_400)))
            .unwrap();

        let screen: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();

        assert!(screen.contains("40 x 8"), "{screen}");
        assert!(screen.contains("00:03.4"), "{screen}");
        assert!(screen.contains("q or Esc to quit"), "{screen}");
    }
}
