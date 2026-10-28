//! Where the time went: a day or a week of the record of working time (M2.9).
//!
//! Two views of one record. **A day** is its totals — how long anything was
//! going, then each account, its projects and their tickets — followed by the
//! day as it happened, stretch by stretch. **A week** is the totals alone,
//! Monday to Sunday. Tab swaps the two; left and right step back and forward
//! a day or a week; nothing here changes anything.
//!
//! It is a reference, never a timesheet. The numbers are the minutes the
//! record saw, unrounded, and Josh decides what to log from them — which is
//! why nothing here exports, rounds or edits.
//!
//! Like the archived list, the panel is the daemon's answer to one question.
//! Stepping to another day asks again ([`Action::ShowTime`]), and the answer
//! puts up a fresh panel in this one's place.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use unicode_width::UnicodeWidthStr;

use wf_core::clock::{self, DAY};
use wf_core::proto::TimeReport;

use crate::input::{Action, Key, KeyChord};
use crate::model::time::{covered, hm, totals, TimeView};
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::{centered, panel, Overlay, OverlayOutcome};

/// What the panel is called, and how an answer finds the one it replaces.
pub const TITLE: &str = "your time";

const WIDTH: u16 = 72;

/// One line of the panel.
enum Row {
    Blank,
    /// Words on the left, and a duration lined up on the right.
    Item {
        indent: usize,
        label: String,
        role: Role,
        value: String,
    },
    /// A line of the day as it happened: when, how long, and what.
    Log(String, String, String),
}

pub struct Hours {
    view: TimeView,
    heading: String,
    rows: Vec<Row>,
    scroll: usize,
    /// Rows the last frame had room for (Rule 1).
    height: usize,
}

impl Hours {
    pub fn new(view: TimeView, report: &TimeReport) -> Hours {
        Hours {
            view,
            heading: heading(view),
            rows: rows(view, report),
            scroll: 0,
            height: 0,
        }
    }

    fn scroll_by(&mut self, delta: isize) -> OverlayOutcome {
        let max = self.rows.len().saturating_sub(self.height.max(1));
        self.scroll = self.scroll.saturating_add_signed(delta).min(max);
        OverlayOutcome::Consumed
    }
}

/// `Wed 28 Oct`, or `week of Mon 26 Oct`.
fn heading(view: TimeView) -> String {
    let day = day_name(view.day);
    if view.week {
        format!("week of {day}")
    } else {
        day
    }
}

fn day_name(unix: u64) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let (_, month, day) = clock::date(unix);
    format!(
        "{} {day} {}",
        DAYS[clock::weekday(unix) as usize],
        MONTHS[(month as usize).saturating_sub(1).min(11)]
    )
}

fn clock_time(unix: u64) -> String {
    let (h, m) = clock::time_of_day(unix);
    format!("{h:02}:{m:02}")
}

fn rows(view: TimeView, report: &TimeReport) -> Vec<Row> {
    let t = totals(&report.spans);
    let mut rows = Vec::new();
    if t.accounts.is_empty() {
        rows.push(Row::Item {
            indent: 0,
            label: "nothing was counted".to_string(),
            role: Role::Dim,
            value: String::new(),
        });
        return rows;
    }
    let summed: u64 = t.accounts.iter().map(|a| a.summed).sum();
    rows.push(Row::Item {
        indent: 0,
        label: format!("busy {}", hm(t.busy)),
        role: Role::Text,
        value: format!("project time {}", hm(summed)),
    });
    for account in &t.accounts {
        rows.push(Row::Blank);
        let name = if account.account.is_empty() {
            "no account".to_string()
        } else {
            account.account.clone()
        };
        rows.push(Row::Item {
            indent: 0,
            label: format!("{name}  busy {}", hm(account.busy)),
            role: Role::Accent,
            value: hm(account.summed),
        });
        for p in &account.projects {
            rows.push(Row::Item {
                indent: 2,
                label: p.name.clone(),
                role: Role::Text,
                value: hm(p.secs),
            });
            for (ticket, secs) in &p.tickets {
                rows.push(Row::Item {
                    indent: 4,
                    label: ticket.clone(),
                    role: Role::Muted,
                    value: hm(*secs),
                });
            }
            if p.away > 0 {
                rows.push(Row::Item {
                    indent: 4,
                    label: "in another app".to_string(),
                    role: Role::Muted,
                    value: hm(p.away),
                });
            }
        }
    }
    if !view.week {
        rows.push(Row::Blank);
        rows.push(Row::Item {
            indent: 0,
            label: "as it happened".to_string(),
            role: Role::Accent,
            value: String::new(),
        });
        for s in &report.spans {
            let when = format!("{}-{}", clock_time(s.start), clock_time(s.end));
            let mut what = vec![s.project.clone()];
            if !s.account.is_empty() {
                what.insert(0, s.account.clone());
            }
            if !s.ticket.is_empty() {
                what.push(s.ticket.clone());
            }
            if s.away {
                what.push("another app".to_string());
            }
            rows.push(Row::Log(when, hm(covered(&[s])), what.join(", ")));
        }
    }
    rows
}

impl Overlay for Hours {
    fn title(&self) -> &str {
        TITLE
    }

    fn on_key(&mut self, chord: KeyChord, _fx: &mut Vec<Effect>) -> OverlayOutcome {
        let page = (self.height as isize - 1).max(1);
        let v = self.view;
        match chord.key {
            Key::Esc => OverlayOutcome::Close,
            Key::Tab => OverlayOutcome::Act(Action::ShowTime(TimeView {
                day: v.day,
                week: !v.week,
            })),
            Key::Left => OverlayOutcome::Act(Action::ShowTime(v.step(false))),
            Key::Right => OverlayOutcome::Act(Action::ShowTime(v.step(true))),
            Key::Down => self.scroll_by(1),
            Key::Up => self.scroll_by(-1),
            Key::PageDown => self.scroll_by(page),
            Key::PageUp => self.scroll_by(-page),
            _ => OverlayOutcome::Consumed,
        }
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        centered(screen, WIDTH, self.rows.len() as u16 + 4)
    }

    fn measured(&mut self, area: Rect) -> bool {
        let before = (self.height, self.scroll);
        // The border, and the heading with a blank under it.
        self.height = area.height.saturating_sub(4) as usize;
        let max = self.rows.len().saturating_sub(self.height.max(1));
        self.scroll = self.scroll.min(max);
        before != (self.height, self.scroll)
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        let arrows = if caps.unicode { "←→" } else { "lt/rt" };
        let other = if self.view.week { "day" } else { "week" };
        let hint = format!("{arrows} {}{sep}tab {other}{sep}esc", step_name(self.view));
        let inner = panel(frame, area, theme, caps, TITLE, &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let width = inner.width as usize;
        let mut lines = vec![
            Line::styled(self.heading.clone(), theme.style(Role::Accent).bold()),
            Line::raw(""),
        ];
        for row in self.rows.iter().skip(self.scroll) {
            lines.push(match row {
                Row::Blank => Line::raw(""),
                Row::Item {
                    indent,
                    label,
                    role,
                    value,
                } => {
                    let pad = width.saturating_sub(indent + label.width() + value.width());
                    Line::from(vec![
                        Span::raw(" ".repeat(*indent)),
                        Span::styled(label.clone(), theme.style(*role)),
                        Span::raw(" ".repeat(pad.max(1))),
                        Span::styled(value.clone(), theme.style(Role::Text)),
                    ])
                }
                Row::Log(when, long, what) => Line::from(vec![
                    Span::styled(format!("{when}  "), theme.style(Role::Muted)),
                    Span::styled(format!("{long:>5}  "), theme.style(Role::Text)),
                    Span::styled(what.clone(), theme.style(Role::Muted)),
                ]),
            });
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn step_name(view: TimeView) -> &'static str {
    if view.week {
        "week"
    } else {
        "day"
    }
}

impl TimeView {
    /// The day before or after, or the week.
    pub fn step(self, forward: bool) -> TimeView {
        let by = if self.week { 7 * DAY } else { DAY };
        // Aimed at midday and walked back to midnight, so a day the clocks
        // change on is still one step.
        let aim = if forward {
            self.day + by + DAY / 2
        } else {
            self.day.saturating_sub(by) + DAY / 2
        };
        let day = if self.week {
            clock::monday(aim)
        } else {
            clock::midnight(aim)
        };
        TimeView { day, ..self }
    }
}
