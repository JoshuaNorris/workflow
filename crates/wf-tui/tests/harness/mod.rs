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

use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, view, Effect, KeyChord, LayoutReport, Model, Msg};

pub struct App {
    pub model: Model,
    /// Everything `update` emitted since the model was built. Effects are how
    /// the app asks the outside world for something, so a test that wants to
    /// know whether Esc quit asks this rather than a flag on the model.
    pub effects: Vec<Effect>,
    /// What the last frame measured, after the loop's second draw if it took one.
    pub report: LayoutReport,
    terminal: Terminal<TestBackend>,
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

    /// Bytes from the pane's child, as if its PTY had just produced them.
    pub fn output(&mut self, bytes: &str) -> &mut Self {
        self.send(Msg::PaneOutput(bytes.as_bytes().to_vec()));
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

    /// One message straight into `update`, for the ones no key produces.
    pub fn send(&mut self, msg: Msg) -> &mut Self {
        wf_tui::update(&mut self.model, msg, &mut self.effects);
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
