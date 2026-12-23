//! Copying and opening what a session wrapped, off rows Claude Code really drew.
//!
//! `rows/*.txt` are the screens of Claude Code 2.1.357 at the width in the
//! name, given a page of markdown to repeat: its reply, and the same markdown
//! as it shows what a person typed. The markdown is what the copies should
//! come back as.

mod harness;

use harness::{pane, remote, App};
use wf_tui::model::flow::{link_at, links, text};
use wf_tui::term::RemoteScreen;
use wf_tui::theme::{Caps, Theme};
use wf_tui::{sample, Effect, Model, Mods};

const PLAN: &str = "https://github.com/some-organisation/some-repository/blob/main/docs/plan/a-very-long-file-name-that-wraps.md?plain=1&from=120&to=240#L120-L240";
const LOGIN: &str = "https://login.example.com/oauth2/v2.0/authorize?client_id=11111111-2222-3333-4444-555555555555&response_type=code&redirect_uri=https%3A%2F%2Fexample.com%2Fcallback&scope=openid%20profile%20offline_access&state=abcdef0123456789";

const PROSE: &str = "\
This is a long opening paragraph with inline code and bold text that certainly needs to wrap over at least three rows of a narrow terminal, because it goes on well past the width of it. It has two sentences.

A second paragraph, short.

- A bullet that is long enough to wrap over more than one row in a narrow terminal, with a well-known hyphen or two
- short bullet
  - a nested bullet that is also long enough to wrap over more than one row in a narrow terminal window

1. A numbered item that is long enough to wrap over more than one row in a narrow terminal window too
2. short
";

const COMMANDS: &str = "\
cargo run -p wf-daemon --example record -- --out crates/wf-screen/tests/fixtures/powershell.log --cols 120 --rows 30
if true; then
    echo \"indented\"
fi
";

/// The rows as printed, on a screen `cols` wide and as tall as they are. Each
/// is put in its place rather than run on, so a full one wraps nothing.
fn screen(cols: u16, rows: &str) -> RemoteScreen {
    let placed: String = rows
        .lines()
        .enumerate()
        .map(|(i, row)| format!("\x1b[{};1H{row}", i + 1))
        .collect();
    remote(cols, rows.lines().count() as u16, &placed)
}

fn all(screen: &RemoteScreen, rows: &str) -> String {
    text(screen, (0, 0), (rows.lines().count() as u64 - 1, u16::MAX))
}

fn copied(cols: u16, rows: &str) -> String {
    all(&screen(cols, rows), rows)
}

#[test]
fn a_reply_is_copied_as_it_was_written_at_either_width() {
    for (cols, rows) in [
        (80, include_str!("rows/reply.80.txt")),
        (110, include_str!("rows/reply.110.txt")),
    ] {
        let got = copied(cols, rows);
        assert!(got.starts_with(PROSE), "{cols}:\n{got}");
        assert!(got.contains(COMMANDS), "{cols}:\n{got}");
        assert!(got.contains(&format!("\nSee {PLAN} for more.\n")), "{got}");
        assert!(got.contains(&format!("\n{LOGIN}\n")), "{cols}:\n{got}");
        assert!(
            got.contains("\n  A quoted paragraph that is long enough to wrap over more than one row in a narrow terminal window as well\n"),
            "{cols}:\n{got}"
        );
        assert!(got.contains("│ two  │ short"), "a table is left: {got}");
    }
}

#[test]
fn what_a_person_typed_is_copied_as_they_typed_it() {
    let got = copied(110, include_str!("rows/typed.110.txt"));
    assert!(got.contains(&format!("\nSee {PLAN} for more.\n")), "{got}");
    assert!(got.contains(&format!("\n{LOGIN}\n")), "{got}");
    assert!(got.contains(COMMANDS), "{got}");
    assert!(
        got.contains("with a well-known hyphen or two\n- short"),
        "{got}"
    );
}

#[test]
fn wrapped_code_is_joined_and_keeps_its_indents() {
    let got = copied(80, include_str!("rows/code.80.txt"));
    let code = "\
fn main() {
    let result = some_function_with_a_long_name(first_argument, second_argument, third_argument, fourth);
    if result.is_ok() {
        println!(\"a message that is long enough to be wrapped by a narrow terminal, twice over if it is only eighty wide {}\", result.unwrap());
    }
    let short = compute_the_other_thing(first_argument, second_arg);
    let another_binding_name = compute_the_other_thing(first_argument);
}
";
    assert!(got.starts_with(code), "{got}");
}

#[test]
fn a_selection_that_starts_and_ends_inside_a_paragraph() {
    let rows = include_str!("rows/reply.80.txt");
    let got = text(&screen(80, rows), (0, 71), (1, 6));
    assert_eq!(got, "certainly needs");
}

/// Each of these is two lines somebody wrote, long as the first may be.
#[test]
fn a_break_that_may_be_real_is_kept() {
    for rows in [
        // Room for the next word.
        "  a line that stops\n  another",
        // Statements.
        "  let a = one_thing(aaaa);\n  let b = another_thing_yet();",
        // Lined up further in than the margin, and not in a list.
        "      call_a_function(with, arg\n      and_another_function(with)",
        // A comment, a list item, a heading.
        "  // a comment as long as this\n  // continued_on_the_next_one",
        "  - an item that fills the row\n  - another_which_would_not_fit",
        // A program's own output, at the edge.
        "crates/one/src/a_file_n.rs\ncrates/two/src/another_file.rs",
        // Two addresses.
        "  https://example.com/aaaaaaaa\n  https://example.com/bbbbbbbb",
        // A table.
        "  | a cell | another cell   |\n  | something_longer | b |",
    ] {
        let got = copied(30, rows);
        assert_eq!(got.lines().count(), 2, "{got}");
    }
}

#[test]
fn a_shells_own_wrapping_is_undone_exactly() {
    let mut line = "word ".repeat(12);
    line.push_str("end");
    let screen = remote(20, 6, &format!("{line}\r\nnext"));
    assert_eq!(text(&screen, (0, 0), (4, 19)), format!("{line}\nnext"));
}

#[test]
fn the_shared_margin_goes_and_the_rest_of_an_indent_stays() {
    assert_eq!(
        copied(40, "    if a {\n        b\n    }"),
        "if a {\n    b\n}"
    );
}

#[test]
fn an_address_is_whole_from_any_row_of_it() {
    for (cols, rows) in [
        (80, include_str!("rows/reply.80.txt")),
        (110, include_str!("rows/reply.110.txt")),
        (110, include_str!("rows/typed.110.txt")),
    ] {
        let screen = screen(cols, rows);
        let count = rows.lines().count() as u16;
        let found = links(&screen, 0, count);
        for url in [PLAN, LOGIN] {
            let link = found.iter().find(|l| l.url == url).expect("found");
            assert!(link.is_broken());
            for &at in &link.cells {
                assert_eq!(link_at(&screen, at).as_deref(), Some(url));
            }
            // Found as well from a view that starts or ends part-way down it.
            let last = link.cells.last().unwrap().0;
            assert!(links(&screen, last, 1).contains(link));
            assert!(links(&screen, link.cells[0].0, 1).contains(link));
        }
    }
}

#[test]
fn an_address_stops_where_the_sentence_takes_over() {
    let of = |rows: &str| {
        let found = links(&screen(80, rows), 0, 1);
        found.into_iter().map(|l| l.url).collect::<Vec<_>>()
    };
    assert_eq!(of("see (https://a.com/b)."), ["https://a.com/b"]);
    assert_eq!(of("https://a.com/b_(c), or"), ["https://a.com/b_(c)"]);
    assert_eq!(
        of("\"http://a.com\" https://b.com"),
        ["http://a.com", "https://b.com"]
    );
    assert_eq!(of("https:// and nothing"), [""; 0]);

    let code = include_str!("rows/code.80.txt");
    let found = links(&screen(80, code), 0, code.lines().count() as u16);
    let whole = |url: &str| found.iter().filter(|l| l.url == url).count();
    let file = PLAN.split('?').next().unwrap();
    assert_eq!(whole(file), 2, "in a list, and in a quote: {found:?}");
    assert!(found[1].url.ends_with("/n/o/p"), "{found:?}");
}

/// A pane with an address over two rows in it, as Claude lays one out.
fn with_link() -> (App, String) {
    let model = Model::new(sample::tree(), Theme::DARK, Caps::ASCII).with_pane(pane("claude"));
    let mut app = App::with_model(model, 100, 24);
    let width = app.report.pane_viewport.unwrap().width as usize;
    let url = format!("https://example.com/{}", "a".repeat(width));
    let (first, second) = url.split_at(width - 2);
    app.output(&format!(
        "\x1b[?1000h\x1b[?1006h\x1b[1;1H  {first}\x1b[2;1H  {second} then"
    ));
    (app, url)
}

fn opened(app: &App) -> Vec<String> {
    let url = |e: &Effect| match e {
        Effect::OpenLink(url) => Some(url.clone()),
        _ => None,
    };
    app.effects.iter().filter_map(url).collect()
}

#[test]
fn ctrl_click_opens_the_whole_address_and_the_child_hears_nothing() {
    let (mut app, url) = with_link();
    app.click_pane_held(Mods::CTRL, 5, 1);
    assert_eq!(opened(&app), [url]);
    assert!(app.written().is_empty());

    app.click_pane(5, 1);
    assert_eq!(opened(&app).len(), 1, "a plain click is still a click");
    assert!(!app.written().is_empty());
}

#[test]
fn ctrl_click_beside_an_address_is_still_the_childs() {
    let (mut app, _) = with_link();
    app.click_pane_held(Mods::CTRL, 5, 6);
    assert!(opened(&app).is_empty());
    assert!(!app.written().is_empty());
}

#[test]
fn the_host_terminal_is_told_the_whole_of_a_broken_address() {
    let (mut app, url) = with_link();
    let inner = app.report.pane_viewport.unwrap();
    let marked = format!("\x1b]8;id=wf0;{url}\x1b\\a\x1b]8;;\x1b\\");
    let last = app.cell(inner.right() - 1, inner.y);
    assert_eq!(last.symbol(), marked);
    assert_eq!(app.cell(inner.x + 2, inner.y + 1).symbol(), marked);
    assert_eq!(app.cell(inner.x + 1, inner.y + 1).symbol(), " ");

    // One the terminal can see for itself is left to it.
    app.output("\x1b[2J\x1b[1;1Hhttps://example.com");
    assert_eq!(app.cell(inner.x, inner.y).symbol(), "h");
}
