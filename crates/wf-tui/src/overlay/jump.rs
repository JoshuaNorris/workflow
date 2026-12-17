//! Go to any session by typing part of its name.
//!
//! This is the one overlay nebula has that is core rather than accretion. Past
//! roughly twenty sessions the tree stops being navigable by arrow key, and no
//! amount of folding fixes that — you still have to know where the thing is
//! before you can go to it. Typing three letters does not.
//!
//! The list is a **snapshot**, taken when the overlay opens. A daemon delta
//! arriving mid-search must not reorder what is under the cursor, and a session
//! that disappears while you are typing is handled where every stale selection
//! is: `Action::Select` looks its key up and does nothing if it has gone.
//!
//! The harness's named actions sit in the same list, under a marker, because
//! "the thing I want" is one question and answering it in two lists is worse
//! than answering it in one. So do the app's own rare ones — forgetting a
//! project, stopping the background process — which have no key for the same
//! reason: both end whatever is running, neither is undone by doing it again,
//! and a list you type into is where a thing gets read before it is chosen.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::input::{Action, Key, KeyChord};
use crate::model::tree::NodeKind;
use crate::model::Model;
use crate::msg::Effect;
use crate::theme::{Caps, Role, Theme};

use super::fuzzy;
use super::{centered, panel, Overlay, OverlayOutcome};

/// The most rows offered at once. Beyond this, typing another letter is a
/// better move than scrolling, and the list stays a glance rather than a page.
const MAX_ROWS: usize = 12;

/// What choosing a row does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Target {
    /// A node in the tree, by its stable key.
    Node(u64),
    /// A named command, handed back to the harness.
    Harness(&'static str),
    /// One of the app's own, dispatched like any key's.
    App(Action),
}

/// The app's own commands, offered here rather than bound to a letter.
const COMMANDS: &[Action] = &[
    Action::MoveSession,
    Action::Link,
    Action::Forget,
    Action::SetAccount,
    Action::ToggleIsolated,
    Action::StopDaemon,
];

struct Candidate {
    /// What is matched against and shown: the name, plus where it lives, so two
    /// sessions called `main` are told apart.
    text: String,
    /// How far into `text` the name itself starts — everything before it is
    /// context and is drawn muted.
    name_at: usize,
    target: Target,
}

pub struct Jump {
    query: String,
    all: Vec<Candidate>,
    /// Indices into `all`, best first, for the current query.
    hits: Vec<usize>,
    /// Which of `hits` the cursor is on.
    cursor: usize,
    /// First visible hit, so a cursor past the bottom of a short panel still
    /// shows. Only ever set through [`Jump::show_cursor`].
    scroll: usize,
    /// Rows the last frame had room for. **Zero until the first frame**, which
    /// is honest rather than optimistic: guessing high here lets a Page Down
    /// arriving before the first draw move the cursor further than the panel
    /// can show, and paging one row when we do not know is a smaller wrong
    /// answer than paging twelve.
    height: usize,
}

impl Jump {
    pub fn new(m: &Model) -> Jump {
        let mut all = Vec::new();
        // Every node, not every *row*: a session folded out of sight is the one
        // most in need of a way to reach it, and it has no row.
        for node in m.tree.nodes() {
            // Sessions only. A project is where you already are; it is the
            // sessions under it that are hard to find.
            if node.kind != NodeKind::Session {
                continue;
            }
            let context = ancestry(m, node.id);
            let name_at = context.len();
            all.push(Candidate {
                text: format!("{context}{}", node.label),
                name_at,
                target: Target::Node(node.key),
            });
        }
        for action in m.harness.actions() {
            all.push(Candidate {
                text: action.label.to_string(),
                name_at: 0,
                target: Target::Harness(action.id),
            });
        }
        for &action in COMMANDS {
            all.push(Candidate {
                text: action.label().to_string(),
                name_at: 0,
                target: Target::App(action),
            });
        }

        let mut jump = Jump {
            query: String::new(),
            all,
            hits: Vec::new(),
            cursor: 0,
            scroll: 0,
            height: 0,
        };
        jump.refilter();
        jump
    }

    /// Rank every candidate against the query and put the cursor back at the
    /// top — a new letter means a new list, and leaving the cursor where it was
    /// selects whatever happens to have moved under it.
    fn refilter(&mut self) {
        let mut scored: Vec<(usize, i32)> = self
            .all
            .iter()
            .enumerate()
            .filter_map(|(i, c)| fuzzy::score(&c.text, &self.query).map(|m| (i, m.score)))
            .collect();
        // Ties keep the tree's own order, which is the order on screen — a
        // stable sort is the whole reason that holds.
        scored.sort_by_key(|&(_, score)| -score);
        self.hits = scored.into_iter().map(|(i, _)| i).collect();
        self.cursor = 0;
        self.scroll = 0;
    }

    fn move_cursor(&mut self, delta: isize) -> OverlayOutcome {
        if self.hits.is_empty() {
            return OverlayOutcome::Consumed;
        }
        let last = self.hits.len() - 1;
        self.cursor = self.cursor.saturating_add_signed(delta).min(last);
        self.show_cursor();
        OverlayOutcome::Consumed
    }

    /// How far a page is. One row until the first frame has been measured.
    fn page(&self) -> usize {
        self.height.max(1)
    }

    /// Put the scroll where the cursor is visible, and nowhere else.
    ///
    /// The one place `scroll` is written, because the bug it replaces came from
    /// having two: a key moved the cursor and clamped, a resize clamped the
    /// scroll, and neither reconciled them — so shrinking the panel stranded
    /// the cursor off the bottom, with no caret on any visible row and Enter
    /// jumping somewhere you could not see.
    ///
    /// Returns whether anything moved.
    fn show_cursor(&mut self) -> bool {
        let before = self.scroll;
        let height = self.page();
        // Never leave blank rows below a list long enough to fill them.
        let furthest = self.hits.len().saturating_sub(height);
        self.scroll = self.scroll.min(furthest);
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor >= self.scroll + height {
            self.scroll = self.cursor + 1 - height;
        }
        before != self.scroll
    }

    fn choose(&self, fx: &mut Vec<Effect>) -> OverlayOutcome {
        let Some(&index) = self.hits.get(self.cursor) else {
            // Nothing matched. Closing on Enter is the least surprising thing:
            // the alternative is a modal that will not go away.
            return OverlayOutcome::Close;
        };
        match self.all[index].target {
            Target::Node(key) => OverlayOutcome::Act(Action::Select(key)),
            Target::Harness(id) => {
                fx.push(Effect::Harness(id));
                OverlayOutcome::Close
            }
            Target::App(action) => OverlayOutcome::Act(action),
        }
    }

    fn type_in(&mut self, text: &str) -> OverlayOutcome {
        // Control characters would be invisible in the field and match nothing;
        // a newline in a pasted branch name is the one that actually happens.
        self.query.extend(text.chars().filter(|c| !c.is_control()));
        self.refilter();
        OverlayOutcome::Consumed
    }

    /// How wide the panel wants to be: the longest candidate, within reason.
    fn width(&self) -> u16 {
        let widest = self
            .all
            .iter()
            .map(|c| c.text.chars().count())
            .max()
            .unwrap_or(20);
        (widest.clamp(24, 60) as u16).saturating_add(6)
    }

    fn rows(&self) -> usize {
        self.hits.len().clamp(1, MAX_ROWS)
    }

    /// Whether the list is showing everything that matched.
    fn all_shown(&self) -> bool {
        self.height == 0 || self.hits.len() <= self.height
    }
}

/// `project/worktree/` for a session, so two sessions with the same name are
/// told apart — and so typing the project's name narrows to its sessions.
fn ancestry(m: &Model, id: crate::model::tree::NodeId) -> String {
    let mut parts = Vec::new();
    let mut at = m.tree.node(id).parent;
    while let Some(node) = at {
        parts.push(m.tree.node(node).label.clone());
        at = m.tree.node(node).parent;
    }
    parts.reverse();
    if parts.is_empty() {
        return String::new();
    }
    format!("{}/", parts.join("/"))
}

impl Overlay for Jump {
    fn title(&self) -> &str {
        "jump"
    }

    fn on_key(&mut self, chord: KeyChord, fx: &mut Vec<Effect>) -> OverlayOutcome {
        // A modified key is not typing. Ctrl+U clearing the line is the one
        // worth having; the rest fall through to being swallowed.
        if chord.mods.ctrl && chord.key == Key::Char('u') {
            self.query.clear();
            self.refilter();
            return OverlayOutcome::Consumed;
        }
        if !chord.mods.is_none() && !chord.mods.shift {
            return OverlayOutcome::Consumed;
        }
        match chord.key {
            Key::Esc => OverlayOutcome::Close,
            Key::Enter => self.choose(fx),
            Key::Down => self.move_cursor(1),
            Key::Up => self.move_cursor(-1),
            Key::PageDown => self.move_cursor(self.page() as isize),
            Key::PageUp => self.move_cursor(-(self.page() as isize)),
            Key::Backspace => {
                self.query.pop();
                self.refilter();
                OverlayOutcome::Consumed
            }
            Key::Char(c) => {
                let mut buffer = [0u8; 4];
                self.type_in(c.encode_utf8(&mut buffer))
            }
            _ => OverlayOutcome::Consumed,
        }
    }

    fn on_paste(&mut self, text: &str, _fx: &mut Vec<Effect>) -> OverlayOutcome {
        self.type_in(text)
    }

    fn size_hint(&self, screen: Rect) -> Rect {
        // +1 for the filter line, +2 for the border.
        centered(screen, self.width(), self.rows() as u16 + 3)
    }

    fn measured(&mut self, area: Rect) -> bool {
        // Exactly what `draw` gets: the border takes two rows and the filter
        // line takes one. The two used to differ by one at three rows high,
        // where the model thought it had a row the panel did not draw.
        let height = area.height.saturating_sub(3) as usize;
        let last = self.hits.len().saturating_sub(1);
        let before = (self.height, self.cursor, self.scroll);
        self.height = height;
        self.cursor = self.cursor.min(last);
        self.show_cursor();
        before != (self.height, self.cursor, self.scroll)
    }

    fn draw(&self, frame: &mut Frame, area: Rect, theme: &Theme, caps: Caps) {
        let sep = caps.separator();
        let hint = match self.hits.len() {
            0 => format!("no match{sep}esc"),
            n if !self.all_shown() => format!("{n} matches{sep}esc"),
            _ => format!("enter{sep}esc"),
        };
        let inner = panel(frame, area, theme, caps, "jump to", &hint);
        if inner.width == 0 || inner.height == 0 {
            return;
        }

        // The key that opened it, as the prompt. It used to be a chevron,
        // which in ASCII is the same character that marks the selected row —
        // so the line you type into and the row you are on looked identical at
        // the left edge.
        let prompt = '/';
        let mut lines = vec![Line::from(vec![
            Span::styled(format!("{prompt} "), theme.style(Role::Accent)),
            Span::styled(self.query.clone(), theme.style(Role::Text)),
            // A block rather than the host cursor: the real one belongs to the
            // pane, and moving it here would put a caret in two places at once
            // on the frame where the pane also asked for it.
            Span::styled(caps.pick('▏', '_').to_string(), theme.style(Role::Accent)),
        ])];

        let room = inner.height.saturating_sub(1) as usize;
        for (offset, &index) in self.hits.iter().skip(self.scroll).take(room).enumerate() {
            let selected = self.scroll + offset == self.cursor;
            lines.push(self.row(index, selected, theme, caps, inner.width));
        }
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

impl Jump {
    fn row(
        &self,
        index: usize,
        selected: bool,
        theme: &Theme,
        caps: Caps,
        width: u16,
    ) -> Line<'static> {
        let candidate = &self.all[index];
        let hit = fuzzy::score(&candidate.text, &self.query);
        let at = hit.map(|m| m.at).unwrap_or_default();
        // The caret is what marks the cursor, not a bar: a full-width
        // selection bar would have to be padded to the panel's width, and a
        // bar that stops halfway is worse than no bar.
        let base = if selected {
            theme.style(Role::Text).bold()
        } else {
            theme.style(Role::Muted)
        };
        let context = theme.style(Role::Dim);

        let mut spans = vec![Span::styled(
            if selected { "> " } else { "  " }.to_string(),
            theme.style(Role::Accent),
        )];
        // Cut from the *front*, not the back. These are paths, and a
        // Windows worktree path spends a hundred characters getting to the
        // part that tells one session from another. The end is what you
        // typed and what you are reading.
        let marker = !matches!(candidate.target, Target::Node(_));
        let skip = cut(&candidate.text, width, marker);
        if skip > 0 {
            spans.push(Span::styled(
                caps.pick('…', '~').to_string(),
                theme.style(Role::Dim),
            ));
        }
        for (byte, ch) in candidate.text.char_indices().skip(skip) {
            // A matched character is bold; the ancestry in front of the name
            // stays muted so the name itself is what the eye lands on.
            let mut style = if byte < candidate.name_at {
                context
            } else {
                base
            };
            if at.contains(&byte) {
                style = style.patch(theme.style(Role::Accent)).bold();
            }
            spans.push(Span::styled(ch.to_string(), style));
        }
        if marker {
            spans.push(Span::styled(MARKER, theme.style(Role::Muted)));
        }
        Line::from(spans)
    }
}

/// What marks a row that runs a command rather than going somewhere.
const MARKER: &str = "  action";

/// How many characters off the front of a candidate have to go for the rest
/// to fit in `width`. Zero when it already does.
fn cut(text: &str, width: u16, marker: bool) -> usize {
    // The caret in front, the ellipsis that replaces what is cut, and the
    // marker on the end — which is part of the row and so part of its budget,
    // rather than something appended past the edge afterwards.
    let taken = 3 + if marker { MARKER.chars().count() } else { 0 };
    let room = (width as usize).saturating_sub(taken);
    text.chars().count().saturating_sub(room)
}
