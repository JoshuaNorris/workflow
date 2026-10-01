//! **The table is kept honest mechanically**, the way a fixture's `.recipe`
//! is (T19).
//!
//! None of these can tell whether a finding is *true* — only the CLI can say
//! that, and the table says how to ask it. What they stop is the three ways a
//! table like this dies quietly: a row that does not say enough to act on, a
//! row pointing at a file somebody has since moved, and the habit it was
//! written to replace — a version named in a comment somewhere, where nobody
//! debugging a dead red dot will ever find it.
//!
//! Nothing here fails because the CLI on this machine is newer. That is the
//! ordinary case and it is a log line, never a red suite.

use std::path::{Path, PathBuf};

use wf_agent::known::{self, FINDINGS, UNKNOWN};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the repository root is two above a crate")
        .to_path_buf()
}

/// A row nobody can act on is not a record of anything.
#[test]
fn every_finding_says_enough_to_act_on() {
    let mut wrong = Vec::new();
    for finding in FINDINGS {
        let say = |field: &str| format!("{} ({}): {field}", finding.ticket, finding.read_off);
        for (name, value) in [
            ("ticket", finding.ticket),
            ("read_off", finding.read_off),
            ("looked", finding.looked),
            ("what", finding.what),
            ("symptom", finding.symptom),
            ("recheck", finding.recheck),
        ] {
            if value.trim().is_empty() {
                wrong.push(say(&format!("says nothing under `{name}`")));
            }
        }
        if finding.lives_in.is_empty() {
            wrong.push(say("names nowhere this fact is spent"));
        }
        // A version is a number or it is `unknown`. "Probably 2.1.28-something"
        // is the thing this table exists to stop.
        let version = finding.read_off;
        if version != UNKNOWN
            && !version
                .split('.')
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        {
            wrong.push(say(
                "has a `read_off` that is neither a version nor `unknown`",
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "these findings cannot be acted on:\n  {}",
        wrong.join("\n  ")
    );
}

/// **A rename must not orphan a row.** The table's whole value is pointing a
/// person at the code a fact is spent in, so a path that has stopped existing
/// is worse than no path.
#[test]
fn every_finding_points_at_a_file_that_is_still_there() {
    let repo = repo();
    let mut gone = Vec::new();
    for finding in FINDINGS {
        for path in finding.lives_in {
            if !repo.join(path).is_file() {
                gone.push(format!(
                    "{} points at {path}, which is not there",
                    finding.ticket
                ));
            }
        }
    }
    assert!(
        gone.is_empty(),
        "the findings table has been left behind by a move:\n  {}\n\
         Update crates/wf-agent/src/known/findings.rs rather than deleting the row.",
        gone.join("\n  ")
    );
}

/// **One place says which build a fact came off, and it is the table.**
///
/// This is the rule T22 is actually about. Scattering `v2.1.282` through the
/// comments is how the provenance got lost the first time: each one is true
/// where it stands and none of them is findable by somebody who arrives with a
/// symptom rather than with a file open. So a CLI version written anywhere in
/// these two crates' sources has to be one the table names.
///
/// Prose keeps saying it — that is not the problem and this does not stop it.
/// What it stops is a *new* build being named somewhere the table has never
/// heard of.
#[test]
fn no_source_names_a_build_the_table_does_not() {
    let known: Vec<&str> = FINDINGS
        .iter()
        .map(|finding| finding.read_off)
        .filter(|version| *version != UNKNOWN)
        .collect();
    let mut stray = Vec::new();
    for (name, body) in sources() {
        // The table itself, which is allowed to name every build it holds.
        if name.starts_with("wf-agent/src/known/") {
            continue;
        }
        for version in versions_named_in(&body) {
            if !known.contains(&version.as_str()) {
                stray.push(format!("{name} names v{version}"));
            }
        }
    }
    assert!(
        stray.is_empty(),
        "a CLI build is named outside the findings table:\n  {}\n\
         Put it in crates/wf-agent/src/known/findings.rs with what it was read off and \
         what breaks if it has changed, then say `vN.N.N` here if the prose \
         still wants it.",
        stray.join("\n  ")
    );
}

/// Every `.rs` under the two crates this layer owns, named `crate/src/path`.
fn sources() -> Vec<(String, String)> {
    let crates = repo().join("crates");
    let mut found = Vec::new();
    for crate_name in ["wf-agent", "wf-screen"] {
        let src = crates.join(crate_name).join("src");
        collect(&src, &src, crate_name, &mut found);
    }
    found.sort();
    found
}

fn collect(root: &Path, dir: &Path, crate_name: &str, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("src/ should be readable") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            collect(root, &path, crate_name, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let name = path
                .strip_prefix(root)
                .expect("under src/")
                .to_string_lossy()
                .replace('\\', "/");
            let body = std::fs::read_to_string(&path).expect("a source file");
            out.push((format!("{crate_name}/src/{name}"), body));
        }
    }
}

/// Every `vN.N.N` in a body, without the `v`. A bare `2.1.282` is not looked
/// for: it would catch dependency versions, byte counts and the `0.1.0` in a
/// manifest, and the convention in this tree is that a CLI build is written
/// with the `v`.
fn versions_named_in(body: &str) -> Vec<String> {
    let bytes = body.as_bytes();
    let mut found = Vec::new();
    for (at, _) in body.match_indices('v') {
        // Inside a word — `rev1.2.3`, `conv1.0` — is somebody else's number.
        if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') {
            continue;
        }
        let rest: String = body[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let dotted = rest.trim_end_matches('.');
        if dotted.matches('.').count() >= 2 && !dotted.contains("..") {
            found.push(dotted.to_string());
        }
    }
    found
}

/// A harness with nothing recorded against it reads nothing and says nothing,
/// so the suite never touches the machine it is running on.
#[test]
fn a_harness_a_test_invented_is_never_compared_against_the_cli() {
    let mut harness = wf_agent::CLAUDE_CODE;
    harness.id = "test";
    assert!(known::standing(&harness, Path::new("/nowhere")).is_none());
}

/// **The real CLI, on whatever machine this is, without running it.**
///
/// Honest about what it proves: on a machine with no Claude Code — which is
/// every runner — it proves nothing and says so by returning. Where there is
/// one it exercises the whole path the daemon takes, and the one thing it
/// asserts is the one thing that must never change: whatever comes back, it is
/// an answer rather than an error, and if it is worth a line that line sends
/// the reader here.
#[test]
fn the_build_on_this_machine_is_read_rather_than_asked_for() {
    let harness = wf_agent::CLAUDE_CODE;
    let Ok(program) = wf_agent::harness::resolve(harness.program) else {
        return;
    };
    let standing = known::standing(&harness, &program).expect("Claude Code has findings");
    println!("{standing:?}");
    if let Some(line) = standing.said() {
        assert!(
            line.contains("crates/wf-agent/src/known/findings.rs"),
            "{line}"
        );
    }
}

/// **The one line this whole ticket is for, checked as a string.** A person
/// arriving with a dead red dot has to be sent to the table by the log, not by
/// knowing the table exists.
#[test]
fn an_unplaced_notification_points_at_the_table() {
    let standing = known::Standing::Moved {
        version: "99.0.0".into(),
    };
    let line = standing.said().expect("a moved CLI is worth a line");
    assert!(
        line.contains("crates/wf-agent/src/known/findings.rs"),
        "{line}"
    );
    assert!(line.contains(known::read_off()), "{line}");
}
