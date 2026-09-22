//! The two structural rules, as tests rather than as a CI script (D2).
//!
//! The plan called for a shell script in CI. A test is strictly better here: it
//! runs on every `cargo test` on every machine, it needs no CI to exist first —
//! the matrix is still owed by M0 — and it does not have to be written twice for
//! PowerShell and bash. When CI lands, running the suite runs these.
//!
//! Both rules are mechanical on purpose. At 500 lines the right split is
//! obvious; at 3,000 it never is, and by then nobody opens the file to find out.

use std::fs;
use std::path::{Path, PathBuf};

/// Non-test lines. Anything over this and the file wants splitting.
const LIMIT: usize = 500;

/// The adapter rule (D1): the terminal library is named where events enter and
/// where they are translated, and nowhere else. Keeping it to these two is what
/// made the move from crossterm to termina at M3.4 a two-file change.
const TERMINAL_LIBRARY: &str = "termina";
const TERMINAL_ALLOWED: &[&str] = &["main.rs", "input/chord.rs"];

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Every `.rs` file under `src/`, as a path relative to it, with forward slashes
/// so the expected list reads the same on both platforms.
fn sources() -> Vec<(String, String)> {
    let root = src_dir();
    let mut found = Vec::new();
    collect(&root, &root, &mut found);
    found.sort();
    found
}

/// Every `.rs` file under every crate's `src/`, named `crate/path`. The line
/// limit is a repo rule, not a UI one; it lives here only because this is
/// where the tests for it already were.
fn workspace_sources() -> Vec<(String, String)> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .to_path_buf();
    let mut found = Vec::new();
    for entry in fs::read_dir(&crates).expect("crates/ should be readable") {
        let src = entry.expect("a crate").path().join("src");
        if !src.is_dir() {
            continue;
        }
        let name = src
            .parent()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let mut files = Vec::new();
        collect(&src, &src, &mut files);
        found.extend(
            files
                .into_iter()
                .map(|(f, body)| (format!("{name}/{f}"), body)),
        );
    }
    found.sort();
    found
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).expect("src/ should be readable") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            collect(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let name = path
                .strip_prefix(root)
                .expect("under src/")
                .to_string_lossy()
                .replace('\\', "/");
            let body = fs::read_to_string(&path).expect("a source file");
            out.push((name, body));
        }
    }
}

/// Lines outside any `#[cfg(test)]` block. Small unit tests next to a pure
/// function are fine (Rule 4 only sends the app-driving ones to `tests/`), so
/// they must not count against the limit.
fn production_lines(source: &str) -> usize {
    let mut count = 0;
    let mut depth = 0i32;
    let mut in_tests = false;
    let mut opened = false;
    for line in source.lines() {
        if !in_tests && line.trim_start().starts_with("#[cfg(test)]") {
            in_tests = true;
            opened = false;
            depth = 0;
            continue;
        }
        if in_tests {
            depth += line.matches('{').count() as i32;
            depth -= line.matches('}').count() as i32;
            if line.contains('{') {
                opened = true;
            }
            if opened && depth <= 0 {
                in_tests = false;
            }
            continue;
        }
        count += 1;
    }
    count
}

#[test]
fn no_file_is_over_the_limit() {
    let over: Vec<String> = workspace_sources()
        .iter()
        .map(|(name, body)| (name, production_lines(body)))
        .filter(|(_, lines)| *lines > LIMIT)
        .map(|(name, lines)| format!("{name}: {lines} lines"))
        .collect();
    assert!(
        over.is_empty(),
        "these want splitting (Rule 3, {LIMIT} non-test lines):\n{}",
        over.join("\n")
    );
}

#[test]
fn the_terminal_library_is_named_in_two_files_only() {
    // Comments are stripped first: this rule is about what the code depends on,
    // not about whether a doc comment may say the word.
    let offenders: Vec<String> = sources()
        .iter()
        .filter(|(name, _)| !TERMINAL_ALLOWED.contains(&name.as_str()))
        .filter(|(_, body)| {
            body.lines()
                .map(|l| l.split("//").next().unwrap_or(""))
                .any(|code| names_word(code, TERMINAL_LIBRARY))
        })
        .map(|(name, _)| name.clone())
        .collect();
    assert!(
        offenders.is_empty(),
        "{TERMINAL_LIBRARY} belongs to {TERMINAL_ALLOWED:?} alone (D1); found it in {offenders:?}"
    );
}

/// `word` as a whole identifier, so `termina` is found and `terminal` — which
/// every file that draws says — is not.
fn names_word(code: &str, word: &str) -> bool {
    let is_ident = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(word).any(|(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + word.len()..].chars().next();
        !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
    })
}

#[test]
fn the_word_check_does_not_trip_on_terminal() {
    assert!(names_word("use ratatui::termina::Event;", "termina"));
    assert!(!names_word("terminal: &mut Terminal<B>", "termina"));
}

#[test]
fn the_files_the_rules_name_are_still_there() {
    // A rule that silently stops applying because a file was renamed is worse
    // than no rule.
    let names: Vec<String> = sources().into_iter().map(|(name, _)| name).collect();
    for allowed in TERMINAL_ALLOWED {
        assert!(
            names.contains(&allowed.to_string()),
            "{allowed} is gone; the terminal-library rule needs updating"
        );
    }
}
