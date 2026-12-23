//! Rows of the pane read as the text they were laid out from.
//!
//! What a session prints is broken into rows twice over. A terminal breaks a
//! line that reaches its edge, and Claude Code never lets it get that far: it
//! wraps its own text at word boundaries and starts each row at a margin. In
//! both cases the row is layout, not text, and copying it row by row pastes
//! line breaks and margins nobody wrote. This puts the lines back together,
//! for copying ([`text`]) and for finding web addresses ([`links`]).
//!
//! **Nothing on the screen says which breaks are real**, so it is worked out
//! from the rows, by the one thing a wrap cannot hide: a wrapped row is one
//! the next word *would not have fitted on*. Everything else here is there to
//! keep that from joining lines that merely happen to be long, and **when it
//! is not clear, the break stays** — a break left over is seen at once, two
//! lines of code run together are not. The shapes were read off recordings of
//! Claude Code 2.1, not guessed at:
//!
//! * its replies wrap at the pane's full width, what a person typed at one
//!   column less;
//! * a wrapped list item continues under its text, and a wrapped quote repeats
//!   its bar;
//! * a wrapped line of code continues at the *block's* margin, whatever its
//!   own indent was;
//! * a word too long for a row — an address — is cut at the edge, mid-word.

use crate::model::select::Point;
use crate::term::ScreenView;

/// How a row carries on into the next one.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Join {
    /// The terminal broke the line at its edge: the next row follows on
    /// exactly, blanks included.
    Raw,
    /// A word was cut at the edge: the next row follows on after its margin.
    Cut,
    /// The next word went to the next row: a space stood between them.
    Space,
}

/// The margin Claude Code's own text starts at.
const MARGIN: u16 = 2;

/// How far short of the edge an address may be cut, for text laid out in
/// something narrower than the pane.
const SLACK: u16 = 6;

/// The most rows one line is followed over, up or down.
const REACH: u64 = 64;

struct Glyph<'a> {
    col: u16,
    width: u8,
    ch: char,
    combining: &'a [char],
}

/// A row with its trailing blanks gone and its decoration made blank.
struct Row<'a> {
    glyphs: Vec<Glyph<'a>>,
    /// The column after the last thing on it; 0 when there is nothing.
    end: u16,
    /// The column of the first thing on it.
    indent: u16,
    /// The column its text starts at: past a list marker, where it has one.
    content: u16,
    /// Whether a quote's bar was beside it.
    quoted: bool,
}

impl<'a> Row<'a> {
    /// A line not held is an empty row.
    fn read<S: ScreenView>(screen: &'a S, line: u64) -> Row<'a> {
        let mut glyphs: Vec<Glyph> = screen
            .row(line)
            .into_iter()
            .flatten()
            .zip(0u16..)
            .filter(|(cell, _)| cell.width > 0)
            .map(|(cell, col)| Glyph {
                col,
                width: cell.width,
                // The emulator leaves a tab in the cell it was printed at and
                // blanks up to the stop, so as a space it is the right width.
                ch: if cell.ch == '\t' { ' ' } else { cell.ch },
                combining: cell.combining,
            })
            .collect();
        while glyphs.last().is_some_and(|g| g.ch.is_whitespace()) {
            glyphs.pop();
        }
        let mut quoted = false;
        // The dot a reply starts with, the elbow under a tool call and the bar
        // beside a quote are margin, not text.
        while let Some(i) = glyphs.iter().position(|g| !g.ch.is_whitespace()) {
            let decoration = match glyphs[i].ch {
                '●' | '⏺' => glyphs[i].col == 0,
                '⎿' | '▎' => true,
                _ => false,
            };
            if !decoration || glyphs.get(i + 1).is_some_and(|g| !g.ch.is_whitespace()) {
                break;
            }
            quoted |= glyphs[i].ch == '▎';
            glyphs[i].ch = ' ';
        }
        let mut row = Row {
            end: glyphs.last().map_or(0, |g| g.col + g.width as u16),
            indent: 0,
            content: 0,
            quoted,
            glyphs,
        };
        match row.glyphs.iter().position(|g| !g.ch.is_whitespace()) {
            Some(i) => {
                row.indent = row.glyphs[i].col;
                let marker = marker(&row.glyphs[i..]);
                row.content = row.glyphs[i + marker].col;
            }
            None => row.end = 0,
        }
        row
    }

    fn is_blank(&self) -> bool {
        self.end == 0
    }

    fn first(&self) -> char {
        self.chars_from(self.indent).next().unwrap_or(' ')
    }

    fn last(&self) -> char {
        self.glyphs.last().map_or(' ', |g| g.ch)
    }

    fn chars_from(&self, col: u16) -> impl Iterator<Item = char> + '_ {
        self.glyphs
            .iter()
            .skip_while(move |g| g.col < col)
            .map(|g| g.ch)
    }

    /// Its first word, and how many columns that takes.
    fn head(&self) -> (String, u16) {
        let word = self
            .glyphs
            .iter()
            .skip_while(|g| g.col < self.indent)
            .take_while(|g| !g.ch.is_whitespace());
        word.fold((String::new(), 0), |(mut s, w), g| {
            s.push(g.ch);
            (s, w + g.width as u16)
        })
    }

    /// The same of its last word.
    fn tail(&self) -> (String, u16) {
        let start = self
            .glyphs
            .iter()
            .rev()
            .take_while(|g| !g.ch.is_whitespace())
            .last()
            .map_or(self.end, |g| g.col);
        (self.chars_from(start).collect(), self.end - start)
    }

    /// Whether a bracket or a string opened on it is still open at its end.
    fn unclosed(&self) -> bool {
        let count = |set: &str| self.glyphs.iter().filter(|g| set.contains(g.ch)).count();
        count("([") > count(")]") || count("\"") % 2 == 1
    }

    /// Part of a table, a box or a rule: never a line of text to carry on.
    fn is_drawn(&self) -> bool {
        let line = |c| ('\u{2500}'..='\u{259f}').contains(&c);
        line(self.first()) || line(self.last()) || self.first() == '|'
    }

    /// Whether it starts something of its own, whatever came before it.
    fn starts_afresh(&self) -> bool {
        let (word, _) = self.head();
        self.content > self.indent
            || word.starts_with("//")
            || word == ">"
            || word.chars().all(|c| c == '#')
    }

    fn push(&self, out: &mut String, from: u16, to: u16) {
        for g in &self.glyphs {
            if g.col >= from && g.col <= to {
                out.push(g.ch);
                out.extend(g.combining);
            }
        }
    }
}

/// How many glyphs a list marker and the blanks after it take, at the start of
/// `glyphs`. 0 where there is none.
fn marker(glyphs: &[Glyph]) -> usize {
    let word = glyphs
        .iter()
        .take_while(|g| !g.ch.is_whitespace())
        .collect::<Vec<_>>();
    let listed = match word[..] {
        [one] => "-*+•◦▪❯☐☒☑✔✓✗◻◼".contains(one.ch),
        [ref digits @ .., dot] => {
            digits.len() <= 3
                && digits.iter().all(|g| g.ch.is_ascii_digit())
                && matches!(dot.ch, '.' | ')')
        }
        [] => false,
    };
    if !listed {
        return 0;
    }
    glyphs
        .iter()
        .skip(word.len())
        .position(|g| !g.ch.is_whitespace())
        .map_or(0, |blanks| word.len() + blanks)
}

/// How `line` carries on into the one below it, or `None` for a real break.
fn join<S: ScreenView>(screen: &S, line: u64) -> Option<Join> {
    let width = screen.grid_size().0;
    let (a, b) = (Row::read(screen, line), Row::read(screen, line + 1));
    if a.is_blank() || b.is_blank() || a.is_drawn() || b.is_drawn() {
        return None;
    }
    // Something in the last column and in the first of the next row: the
    // terminal's own doing. Text with a margin never looks like this.
    if a.end >= width && b.indent == 0 {
        return Some(Join::Raw);
    }
    let level = b.indent == a.content || b.indent == a.indent;
    if !level && b.indent > a.indent {
        return None;
    }
    let ((tail, tail_width), (head, head_width)) = (a.tail(), b.head());
    let (ends_in_link, starts_link) = (tail.contains("://"), is_link(&head));
    if ends_in_link && starts_link {
        return None;
    }
    // Only a word longer than a whole row is ever cut.
    let slack = if ends_in_link { SLACK } else { 1 };
    let cut = a.end + slack >= width && tail_width + head_width > a.end - b.indent;
    if cut && !starts_link {
        return Some(Join::Cut);
    }

    // The next word would have fitted, so it was not the width that broke this.
    if a.end + 1 + head_width < width {
        return None;
    }
    if b.starts_afresh()
        || matches!(a.last(), ';' | '{' | '}' | '\\')
        || (a.last() == ',' && b.first() == '"')
    {
        return None;
    }
    let wrapped = if level {
        // At the very edge of the pane it is a program's own output, a line of
        // it to a line, unless the row is as good as full.
        if b.indent == 0 {
            a.end + 1 >= width
        } else {
            b.indent <= MARGIN
                || a.content > a.indent
                || (a.quoted && b.quoted)
                || in_list(screen, line, a.indent)
        }
    } else {
        a.unclosed()
    };
    let wide = |c: Option<&Glyph>| c.is_some_and(|g| g.width == 2);
    let spaceless = wide(a.glyphs.last()) && wide(b.glyphs.iter().find(|g| !g.ch.is_whitespace()));
    wrapped.then_some(if spaceless { Join::Cut } else { Join::Space })
}

/// Whether the text at `indent` on `line` belongs to a list item above it.
/// Further in than Claude's margin, anything else lined up is code.
fn in_list<S: ScreenView>(screen: &S, line: u64, indent: u16) -> bool {
    let floor = line.saturating_sub(REACH).max(screen.oldest());
    for line in (floor..line).rev() {
        let row = Row::read(screen, line);
        if row.is_blank() || row.indent > indent {
            return false;
        }
        if row.indent < indent {
            return row.content == indent;
        }
    }
    false
}

fn is_link(word: &str) -> bool {
    let word = word.trim_start_matches(|c: char| c.is_ascii_punctuation());
    word.starts_with("http://") || word.starts_with("https://")
}

/// What was highlighted, from one cell to another with both included, as it
/// was written: wrapped rows are one line again, and the margin every line
/// shares is gone. Indents beyond it stay.
pub fn text<S: ScreenView>(screen: &S, (first, from): Point, (last, to): Point) -> String {
    let joins: Vec<_> = (first..last).map(|line| join(screen, line)).collect();
    // How the row before carries into this one; the first starts a line.
    let into = |line: u64| match line - first {
        0 => None,
        n => joins[n as usize - 1],
    };
    let margin = (first..=last)
        .filter(|&line| into(line).is_none())
        .map(|line| Row::read(screen, line))
        .filter(|row| !row.is_blank())
        // The prompt's own mark hangs in the margin.
        .map(|row| match row.first() {
            '❯' => row.content,
            _ => row.indent,
        })
        .min()
        .unwrap_or(0);

    let mut out = String::new();
    for line in first..=last {
        let row = Row::read(screen, line);
        let join = into(line);
        let skip = match join {
            None => margin,
            Some(Join::Raw) => 0,
            Some(Join::Cut | Join::Space) => row.indent,
        };
        let mut part = String::new();
        row.push(
            &mut part,
            skip.max(if line == first { from } else { 0 }),
            if line == last { to } else { u16::MAX },
        );
        let part = part.trim_end();
        match join {
            None if line == first => {}
            Some(Join::Space) if !part.is_empty() => out.push(' '),
            Some(_) if !part.is_empty() => {}
            _ => out.push('\n'),
        }
        out.push_str(part);
    }
    out
}

/// A web address on the screen.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Link {
    /// The whole of it. Printable ASCII and nothing else, so it is safe to
    /// write into an escape sequence.
    pub url: String,
    /// The cells it is on, in reading order.
    pub cells: Vec<Point>,
}

impl Link {
    pub fn covers(&self, at: Point) -> bool {
        self.cells.binary_search(&at).is_ok()
    }

    /// Whether it runs over more than one row, which is what a terminal
    /// looking for addresses by itself cannot see.
    pub fn is_broken(&self) -> bool {
        self.cells.first().map(|c| c.0) != self.cells.last().map(|c| c.0)
    }
}

/// The addresses with any part on the `count` rows from `top`, whole.
pub fn links<S: ScreenView>(screen: &S, top: u64, count: u16) -> Vec<Link> {
    let carries = |line| matches!(join(screen, line), Some(Join::Raw | Join::Cut));
    let floor = top.saturating_sub(REACH).max(screen.oldest());
    let mut line = top;
    while line > floor && carries(line - 1) {
        line -= 1;
    }
    let mut found = Vec::new();
    while line < top + count as u64 {
        // One line of text, over as many rows as it took.
        let mut run: Vec<(char, Point)> = Vec::new();
        let started = line;
        let mut skip = 0;
        loop {
            let row = Row::read(screen, line);
            let glyphs = row.glyphs.iter().filter(|g| g.col >= skip);
            run.extend(glyphs.map(|g| (g.ch, (line, g.col))));
            let next = join(screen, line);
            line += 1;
            match next {
                Some(Join::Raw) => skip = 0,
                Some(Join::Cut) => skip = Row::read(screen, line).indent,
                _ => break,
            }
            if line - started >= 2 * REACH {
                break;
            }
        }
        find(&run, &mut found);
    }
    found.retain(|l| l.cells.iter().any(|c| c.0 >= top));
    found
}

/// The address under a cell.
pub fn link_at<S: ScreenView>(screen: &S, at: Point) -> Option<String> {
    links(screen, at.0, 1)
        .into_iter()
        .find(|l| l.covers(at))
        .map(|l| l.url)
}

fn find(run: &[(char, Point)], found: &mut Vec<Link>) {
    let starts = |i: usize, s: &str| {
        run[i..].len() > s.len() && s.chars().zip(&run[i..]).all(|(c, r)| c == r.0)
    };
    let mut i = 0;
    while i < run.len() {
        let scheme = ["https://", "http://"].into_iter().find(|s| starts(i, s));
        let Some(scheme) = scheme else {
            i += 1;
            continue;
        };
        let len = run[i..]
            .iter()
            .take_while(|(c, _)| c.is_ascii_graphic() && !"\"<>\\^`{|}".contains(*c))
            .count();
        let mut url: String = run[i..i + len].iter().map(|r| r.0).collect();
        // The sentence's punctuation, not the address's; and a bracket closed
        // that the address never opened.
        while let Some(c) = url.chars().last() {
            let opened = |open: char| url.matches(open).count() >= url.matches(c).count();
            let ours = match c {
                ')' => opened('('),
                ']' => opened('['),
                _ => !".,;:!?'*".contains(c),
            };
            if ours {
                break;
            }
            url.pop();
        }
        if url.len() > scheme.len() {
            let cells = run[i..i + url.len()].iter().map(|r| r.1).collect();
            found.push(Link { url, cells });
        }
        i += len;
    }
}
