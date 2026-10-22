//! The app driven headlessly: feed it keys, read the screen back.
//!
//! Rule 4's other half. Every test in `tests/` goes through this: build a model,
//! push chords at it, assert on the text that came out. Nothing here touches a
//! terminal, and nothing here reaches past the public surface `main.rs` uses —
//! if a test can do it, the real binary can too.

#![allow(dead_code)] // each test binary uses a different slice of this

use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use ratatui::style::Color;
use ratatui::Terminal;

use wf_core::proto::{EntityId, Event, Request};
use wf_core::screen::Grid;
use wf_screen::Screen;
use wf_tui::model::Pane;
use wf_tui::term::RemoteScreen;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, view, Effect, KeyChord, LayoutReport, Model, Mods, Mouse, MouseKind, Msg};

/// The session a hand-made pane shows.
pub const SESSION: EntityId = EntityId(1);

/// A pane on [`SESSION`], blank, at 80×24 until the first frame fits it.
pub fn pane(title: &str) -> Pane {
    pane_on(SESSION, title)
}

/// A pane on a session of the caller's choosing — for a test whose tree keys
/// are not [`SESSION`], and which cares which session the pane is on.
pub fn pane_on(session: EntityId, title: &str) -> Pane {
    Pane::new(session, title, RemoteScreen::new(80, 24))
}

/// A screen showing what `bytes` would put on one, as the daemon would send
/// it: parsed by the daemon's emulator, carried as a frame.
pub fn remote(cols: u16, rows: u16, bytes: &str) -> RemoteScreen {
    let mut emulator = Screen::new(cols, rows);
    emulator.feed(bytes.as_bytes());
    let mut screen = RemoteScreen::new(cols, rows);
    if let Some(frame) = emulator.grid().diff(None, SESSION) {
        screen.apply(&frame);
    }
    screen
}

/// The daemon's half of a session, for `App::output`: its emulator, and the
/// grid it last sent.
struct Daemonside {
    session: EntityId,
    screen: Screen,
    sent: Option<Grid>,
}

pub struct App {
    pub model: Model,
    /// Everything `update` emitted since the model was built. Effects are how
    /// the app asks the outside world for something, so a test that wants to
    /// know whether Esc quit asks this rather than a flag on the model.
    pub effects: Vec<Effect>,
    /// What the last frame measured, after the loop's second draw if it took one.
    pub report: LayoutReport,
    terminal: Terminal<TestBackend>,
    daemon: Option<Daemonside>,
    /// How many of `effects` have been looked at for history requests.
    answered: usize,
    hold_history: bool,
}

impl App {
    pub fn new(width: u16, height: u16) -> App {
        App::with_model(
            Model::new(sample::tree(), Theme::DARK, Caps::ASCII),
            width,
            height,
        )
    }

    pub fn with_model(model: Model, width: u16, height: u16) -> App {
        let mut app = App {
            model,
            effects: Vec::new(),
            report: LayoutReport::default(),
            terminal: Terminal::new(TestBackend::new(width, height)).unwrap(),
            daemon: None,
            answered: 0,
            hold_history: false,
        };
        app.draw();
        app
    }

    /// One frame, plus the layout application the real loop does after it.
    pub fn draw(&mut self) {
        let mut report = LayoutReport::default();
        let model = &self.model;
        self.terminal
            .draw(|frame| view(frame, model, &mut report))
            .unwrap();
        if self.model.apply_layout(&report) {
            let model = &self.model;
            self.terminal
                .draw(|frame| view(frame, model, &mut report))
                .unwrap();
        }
        self.report = report;
    }

    /// Change the terminal's size, and draw at it.
    pub fn resize(&mut self, width: u16, height: u16) -> &mut Self {
        self.terminal.backend_mut().resize(width, height);
        self.terminal
            .resize(ratatui::layout::Rect::new(0, 0, width, height))
            .unwrap();
        self.draw();
        self
    }

    /// Bytes from the pane's child, as the daemon would pass them on: into its
    /// emulator, at the pane's size, and out as the frame that changed.
    pub fn output(&mut self, bytes: &str) -> &mut Self {
        let pane = self.model.pane.as_ref().expect("a pane to print into");
        let (session, (cols, rows)) = (pane.session, pane.size());
        if self.daemon.as_ref().map(|d| d.session) != Some(session) {
            self.daemon = Some(Daemonside {
                session,
                screen: Screen::new(cols, rows),
                sent: None,
            });
        }
        let d = self.daemon.as_mut().unwrap();
        if d.screen.size() != (cols, rows) {
            d.screen.resize(cols, rows);
        }
        d.screen.feed(bytes.as_bytes());
        // The daemon answers the child's questions itself; nothing reaches
        // the app.
        let _ = d.screen.take_replies();
        let grid = d.screen.grid();
        let frame = grid.diff(d.sent.as_ref(), session);
        d.sent = Some(grid);
        if let Some(frame) = frame {
            self.send(Msg::Daemon(Event::Screen(frame)));
        }
        self.draw();
        self
    }

    /// Feed keys and redraw. Takes anything a chord can be made from, so a test
    /// about the tree writes `Key::Down` and a test about routing writes the
    /// chord it means.
    pub fn feed<K>(&mut self, keys: &[K]) -> &mut Self
    where
        K: Copy + Into<KeyChord>,
    {
        for &key in keys {
            self.send(Msg::Key(key.into()));
        }
        self.draw();
        self
    }

    /// One mouse event at screen coordinates, with nothing held, and a redraw.
    pub fn mouse(&mut self, kind: MouseKind, col: u16, row: u16) -> &mut Self {
        self.mouse_held(Mods::NONE, kind, col, row)
    }

    /// The same with something held down (T25) — which only a child that asked
    /// for mouse reports can tell apart from the one above.
    pub fn mouse_held(&mut self, mods: Mods, kind: MouseKind, col: u16, row: u16) -> &mut Self {
        self.send(Msg::Mouse(Mouse {
            kind,
            col,
            row,
            mods,
        }));
        self.draw();
        self
    }

    /// The wheel over the middle of the pane, `notches` times.
    pub fn wheel_pane(&mut self, up: bool, notches: usize) -> &mut Self {
        let inner = self.report.pane_viewport.expect("the pane was drawn");
        let (col, row) = (inner.x + inner.width / 2, inner.y + inner.height / 2);
        let kind = if up {
            MouseKind::WheelUp
        } else {
            MouseKind::WheelDown
        };
        for _ in 0..notches {
            self.mouse(kind, col, row);
        }
        self
    }

    /// A click at a cell of the pane's own screen, zero-based — which is what
    /// the child is told about, so a test can write the cell it means and the
    /// expected report side by side.
    pub fn click_pane(&mut self, col: u16, row: u16) -> &mut Self {
        self.click_pane_held(Mods::NONE, col, row)
    }

    /// The same, with modifiers held. The button goes down and comes back up,
    /// as a real click does: what a click means while scrolled back is decided
    /// when it comes up.
    pub fn click_pane_held(&mut self, mods: Mods, col: u16, row: u16) -> &mut Self {
        let inner = self.report.pane_viewport.expect("the pane was drawn");
        let (x, y) = (inner.x + col, inner.y + row);
        self.mouse_held(mods, MouseKind::Click, x, y);
        self.mouse_held(mods, MouseKind::Release, x, y)
    }

    /// A drag across the pane's own cells, zero-based: down at `from`, held
    /// through `to`, and up there. Either end may be past the pane's edge,
    /// as a signed offset from its top-left.
    pub fn drag_pane(&mut self, from: (i32, i32), to: (i32, i32)) -> &mut Self {
        let inner = self.report.pane_viewport.expect("the pane was drawn");
        let at = |(c, r): (i32, i32)| ((inner.x as i32 + c) as u16, (inner.y as i32 + r) as u16);
        let ((x0, y0), (x1, y1)) = (at(from), at(to));
        self.mouse(MouseKind::Click, x0, y0);
        self.mouse(MouseKind::Drag, x1, y1);
        self.mouse(MouseKind::Release, x1, y1)
    }

    /// Everything put on the clipboard since the model was built, in order.
    pub fn copied(&self) -> Vec<String> {
        self.effects
            .iter()
            .filter_map(|e| match e {
                Effect::Copy(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// How many separate writes went to the child. One write is one frame on
    /// the wire, and a click's two halves must share one or a dropped link can
    /// come between them.
    pub fn writes(&self) -> usize {
        self.effects
            .iter()
            .filter(|e| matches!(e, Effect::PaneWrite(_)))
            .count()
    }

    /// Every byte written to the child since the model was built, in order.
    pub fn written(&self) -> Vec<u8> {
        self.effects
            .iter()
            .filter_map(|e| match e {
                Effect::PaneWrite(bytes) => Some(bytes.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// History requests sent since the model was built.
    pub fn history_asked(&self) -> usize {
        self.effects
            .iter()
            .filter(|e| matches!(e, Effect::Send(Request::History { .. })))
            .count()
    }

    /// Stop answering history requests, so a test can see what a pane shows
    /// while they are on the way.
    pub fn hold_history(&mut self) -> &mut Self {
        self.hold_history = true;
        self
    }

    /// Answer every history request not yet answered, as the daemon would,
    /// from the daemon side's emulator.
    fn answer_history(&mut self) {
        if self.hold_history {
            return;
        }
        while self.answered < self.effects.len() {
            let effect = self.effects[self.answered].clone();
            self.answered += 1;
            let Effect::Send(Request::History {
                session,
                from,
                count,
            }) = effect
            else {
                continue;
            };
            let Some(d) = self.daemon.as_ref().filter(|d| d.session == session) else {
                continue;
            };
            let (from, lines) = d.screen.scrollback(from, count as usize);
            let epoch = d.screen.history().epoch;
            let reply = Event::History {
                session,
                epoch,
                from,
                lines,
            };
            wf_tui::update(&mut self.model, Msg::Daemon(reply), &mut self.effects);
        }
    }

    /// One message straight into `update`, for the ones no key produces.
    pub fn send(&mut self, msg: Msg) -> &mut Self {
        wf_tui::update(&mut self.model, msg, &mut self.effects);
        self.answer_history();
        self
    }

    pub fn quit_requested(&self) -> bool {
        self.effects.iter().any(|e| matches!(e, Effect::Quit))
    }

    /// The screen as lines of text, trailing spaces trimmed.
    pub fn screen(&self) -> Vec<String> {
        let buffer = self.terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    pub fn width(&self) -> u16 {
        self.terminal.backend().buffer().area.width
    }

    pub fn height(&self) -> u16 {
        self.terminal.backend().buffer().area.height
    }

    /// One cell of the last frame, in screen coordinates.
    pub fn cell(&self, x: u16, y: u16) -> Cell {
        self.terminal.backend().buffer()[(x, y)].clone()
    }

    /// Screen coordinates of the first cell of `needle`, which must be ASCII.
    pub fn find(&self, needle: &str) -> (u16, u16) {
        let buffer = self.terminal.backend().buffer();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let run: String = (x..buffer.area.width)
                    .map(|i| buffer[(i, y)].symbol())
                    .collect();
                if run.starts_with(needle) {
                    return (x, y);
                }
            }
        }
        panic!(
            "{needle:?} is not on screen:
{}",
            self.dump()
        )
    }

    pub fn line_containing(&self, needle: &str) -> String {
        self.screen()
            .into_iter()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line contains {needle:?} in:\n{}", self.dump()))
    }

    pub fn shows(&self, needle: &str) -> bool {
        self.screen().iter().any(|l| l.contains(needle))
    }

    /// The topmost overlay's own rows, cut out of the frame.
    ///
    /// Without this a test about a list cannot tell the list from the tree
    /// behind it — every session name it is filtering is also a row on screen.
    pub fn overlay_lines(&self) -> Vec<String> {
        let area = self.report.overlay.expect("an overlay was drawn");
        let buffer = self.terminal.backend().buffer();
        (area.y..area.bottom())
            .map(|y| {
                (area.x..area.right())
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    /// Whether the topmost overlay — not the screen — shows this.
    pub fn overlay_shows(&self, needle: &str) -> bool {
        self.overlay_lines().iter().any(|l| l.contains(needle))
    }

    pub fn overlay_line(&self, needle: &str) -> String {
        self.overlay_lines()
            .into_iter()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| {
                panic!(
                    "no overlay line contains {needle:?} in:\n{}",
                    self.overlay_lines().join("\n")
                )
            })
    }

    /// Foreground colour of the first cell of the line containing `needle`,
    /// skipping the border and indentation.
    pub fn dot_color(&self, needle: &str) -> Color {
        let buffer = self.terminal.backend().buffer();
        let y = (0..buffer.area.height)
            .find(|&y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .contains(needle)
            })
            .unwrap_or_else(|| panic!("no line contains {needle:?} in:\n{}", self.dump()));
        let label_x = (0..buffer.area.width)
            .find(|&x| {
                (x..buffer.area.width)
                    .map(|i| buffer[(i, y)].symbol())
                    .collect::<String>()
                    .starts_with(needle)
            })
            .expect("label column");
        // `<dot><space><label>` — the dot is two columns left of the label.
        buffer[(label_x - 2, y)].fg
    }

    pub fn selected_label(&self) -> String {
        let row = &self.model.tree.rows()[self.model.tree.selected_index()];
        row.label.clone()
    }

    pub fn dump(&self) -> String {
        self.screen().join("\n")
    }
}
