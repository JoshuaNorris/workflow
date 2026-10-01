//! **What this app knows about Claude Code, which build it read it off, and
//! what goes quiet if that has stopped being true.**
//!
//! Start here when the red dot never lights, when a new task sits on a
//! question nobody asked, or when a row claims to be working over a CLI that
//! has finished. Every fact below was read off a real build on a real day, and
//! every one of them can rot the day the CLI ships again. What this module
//! stops is it rotting *silently* — which was T22, and which is a different
//! problem from the facts being wrong.
//!
//! Three parts:
//!
//! * [`findings`] — **the table, and the one read**: `known/findings.rs`, a
//!   file of nothing but data. One row per load-bearing fact: the ticket it
//!   came out of, the build it was read off, where in this tree it is spent,
//!   **what a person sees when it is no longer true**, and how to look again.
//!   Nothing else in the tree should be telling you which version a fact came
//!   from; there is a test that says so.
//! * [`standing`] — what the CLI on this machine is, against that table.
//! * [`say_once`] and [`surprised_by`] — the two moments the log says it.
//!   `say_once` is the first launch of a daemon's life; `surprised_by` is the
//!   CLI sending something this build does not place, which is the symptom
//!   arriving rather than the version differing.
//!
//! **A mismatch is never a refusal.** A newer CLI is the ordinary case — it
//! happens every few days — and nothing here may stop a launch, fail a test,
//! or take a decision away from the person. The whole outcome of a mismatch is
//! a line in the daemon's log pointing at the table.
//!
//! **The version is read, not asked for.** Claude Code installs by npm as
//! `claude.cmd` beside `node_modules/@anthropic-ai/claude-code/bin/claude.exe`
//! — the layout [`crate::harness::resolve`] already walks to keep `cmd.exe`
//! out of the launch — and the `package.json` two directories above the
//! program says the version in 1.5 KB of JSON. The launch has already resolved
//! the program, so the version costs one small file read and nothing else.
//!
//! Which is why **`claude --version` is never run**. It is a 245 MB binary and
//! starting it is a few hundred milliseconds on Windows, on a thread that has
//! a session to launch; doing it per launch is plainly wrong and doing it once
//! per daemon still blocks the first one for no gain. A CLI installed some
//! other way, with no `package.json` to read, is reported as unknown with that
//! command named in the line, so the person can spend the half second we would
//! not. Being unable to tell is not an error either.
//!
//! **`unknown` is a real answer here**, as it is in a fixture's `.recipe`
//! (T19). Several of these facts come out of the hook spike, which predates
//! anybody writing a version down. Saying so is worth more than inventing a
//! number: it tells a reader the fact is *less* anchored than the ones with a
//! build against them, which is true and useful.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::harness::Harness;

pub mod findings;

pub use findings::{Finding, FINDINGS, UNKNOWN};

/// **Where each harness writes its own version down**: the npm package to
/// expect in a `package.json` beside the resolved program, by harness id.
///
/// Here rather than as a field on [`Harness`] for two reasons. `Harness` is
/// the shape of a *launch* — which flag carries the model — and this is the
/// shape of what we know about a CLI; they rot on different clocks. And a
/// field would be a change to a struct four crates build literals of, for a
/// fact only this module reads. Keeping it here is also what lets the whole
/// of T22 be one module, which was the point of it.
///
/// A harness not named here is never compared against anything, which is what
/// keeps a harness a test invented from reading the machine the test is
/// running on.
const PACKAGES: &[(&str, &str)] = &[("claude", "@anthropic-ai/claude-code")];

/// How many distinct surprises are worth saying before the point is made.
const SURPRISES: usize = 16;

/// The newest build anything in [`FINDINGS`] was read off. What "the CLI has
/// moved" is measured against.
pub fn read_off() -> &'static str {
    FINDINGS
        .iter()
        .map(|finding| finding.read_off)
        .filter(|version| *version != UNKNOWN)
        .max_by(|a, b| parts(a).cmp(&parts(b)))
        .unwrap_or(UNKNOWN)
}

/// A dotted version as numbers, so `2.1.9` sorts below `2.1.10`. Anything that
/// is not a number sorts as zero, which is good enough for a comparison whose
/// only outcome is a log line.
fn parts(version: &str) -> Vec<u64> {
    version
        .trim_start_matches('v')
        .split('.')
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// Where the CLI on this machine stands against [`FINDINGS`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Standing {
    /// The build the newest of these was read off. Nothing to say.
    AsRead { version: String },
    /// Newer. **The ordinary case**, and not a problem — only a reason to read
    /// the table first if something has gone quiet.
    Moved { version: String },
    /// Older than the build these were read off, which happens when somebody
    /// pins a CLI or a machine has not updated.
    Behind { version: String },
    /// We could not tell, and did not spend a process asking.
    Unknown { why: String },
}

/// This harness has nothing recorded against it, so there is nothing to
/// compare — every harness but Claude Code, including the ones tests invent.
pub const NOTHING_RECORDED: Option<Standing> = None;

impl Standing {
    /// One line for the daemon's log, said the way a person reads a log, or
    /// `None` when there is honestly nothing worth a line.
    pub fn said(&self) -> Option<String> {
        let read_off = read_off();
        let here = "crates/wf-agent/src/known/findings.rs";
        match self {
            Standing::AsRead { .. } => None,
            Standing::Moved { version } => Some(format!(
                "Claude Code {version} is newer than the {read_off} these findings were \
                 read off. Not a problem; but if a red dot or a task start has gone \
                 quiet, {here} says which fact came off which build and what each one \
                 breaks."
            )),
            Standing::Behind { version } => Some(format!(
                "Claude Code {version} is older than the {read_off} these findings were \
                 read off. {here} says which fact came off which build; the ones about \
                 hook events are what an older build is likeliest to disagree with."
            )),
            Standing::Unknown { why } => Some(format!(
                "cannot tell which Claude Code this is ({why}); the findings in {here} \
                 were read off {read_off}. Run `claude --version` if that matters — \
                 this app will not, because it costs more than it is worth on every \
                 launch."
            )),
        }
    }
}

/// Where the CLI at `program` stands. `None` for a harness with nothing
/// recorded against it.
///
/// Costs one small file read. Never errors, never panics, and never asks the
/// program anything.
pub fn standing(harness: &Harness, program: &Path) -> Option<Standing> {
    let package = package_of(harness)?;
    let version = match version_beside(program, package) {
        Ok(version) => version,
        Err(why) => return Some(Standing::Unknown { why }),
    };
    let read_off = read_off();
    Some(match parts(&version).cmp(&parts(read_off)) {
        std::cmp::Ordering::Equal => Standing::AsRead { version },
        std::cmp::Ordering::Greater => Standing::Moved { version },
        std::cmp::Ordering::Less => Standing::Behind { version },
    })
}

/// The package to expect beside this harness's program, if anything here
/// knows about it at all.
pub fn package_of(harness: &Harness) -> Option<&'static str> {
    PACKAGES
        .iter()
        .find(|(id, _)| *id == harness.id)
        .map(|(_, package)| *package)
}

/// The version out of the `package.json` npm installed beside the program.
///
/// Walks up from the resolved program — `…/<package>/bin/claude.exe` — and
/// takes the first `package.json` that names itself as the package we expect.
/// Checking the name matters: a program somewhere inside an unrelated npm tree
/// would otherwise be given that tree's version, which is worse than not
/// knowing.
pub fn version_beside(program: &Path, package: &str) -> Result<String, String> {
    let program = std::fs::canonicalize(program).unwrap_or_else(|_| program.to_path_buf());
    for dir in program.ancestors().skip(1).take(3) {
        let manifest: PathBuf = dir.join("package.json");
        let Ok(body) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&body) else {
            return Err(format!("{} is not JSON", manifest.display()));
        };
        if json["name"].as_str() != Some(package) {
            continue;
        }
        return match json["version"].as_str() {
            Some(version) if !version.is_empty() => Ok(version.to_string()),
            _ => Err(format!("{} says no version", manifest.display())),
        };
    }
    Err(format!(
        "no {package} package.json above {}",
        program.display()
    ))
}

/// **Said at most once per process**, from the first launch of a daemon's
/// life, when the CLI is not the build these findings were read off.
///
/// Here rather than in the daemon's startup for two reasons: this is the
/// moment the program's path is known and already resolved, and a daemon that
/// never launches anything has nothing to warn about. After the first call it
/// is one atomic load, so the file is read once however many sessions start.
pub fn say_once(harness: &Harness, program: &Path) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if package_of(harness).is_none() || SAID.swap(true, Ordering::Relaxed) {
        return;
    }
    if let Some(line) = standing(harness, program).and_then(|standing| standing.said()) {
        eprintln!("wf-daemon: {line}");
    }
}

/// **The CLI sent something this build does not place.** Said once per
/// distinct value, because the hundredth one tells nobody anything the first
/// did not.
///
/// This is the other half of the table, and the more useful half: a version
/// differing is a reason to look, a surprise arriving is the thing itself.
/// When the red dot stops lighting, this is the line in `daemon.log` that says
/// why, at the moment it happens, naming the fact that has moved.
///
/// Capped at [`SURPRISES`]. The values come off the wire, and a log nobody
/// asked for is a disk anything local can fill — the same argument the
/// payload recorder is off by default for. A CLI that has sent sixteen new
/// names has made the point.
pub fn surprised_by(kind: &str, value: &str) {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashSet::new()));
    {
        let mut seen = seen.lock().expect("the surprise set");
        if seen.len() >= SURPRISES || !seen.insert(format!("{kind}={value}")) {
            return;
        }
    }
    eprintln!(
        "wf-daemon: Claude Code sent a {kind} this build does not place: {value:?}. The \
         list was read off {} — see crates/wf-agent/src/known/findings.rs, which says what each \
         fact breaks.",
        read_off()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_build_anything_was_read_off_is_what_we_compare_with() {
        assert_eq!(read_off(), "2.1.282");
        // And `unknown` never wins it, however many rows carry one.
        assert!(FINDINGS.iter().any(|f| f.read_off == UNKNOWN));
    }

    #[test]
    fn a_version_sorts_by_number_rather_than_by_spelling() {
        assert!(parts("2.1.9") < parts("2.1.10"));
        assert_eq!(parts("v2.1.282"), parts("2.1.282"));
        // Nonsense is zero rather than a panic: the only outcome is a log line.
        assert_eq!(parts("not.a.version"), vec![0, 0, 0]);
    }

    /// Every outcome of a comparison, and **none of them is an error**.
    #[test]
    fn a_newer_cli_is_a_notice_and_never_a_refusal() {
        let moved = Standing::Moved {
            version: "9.9.9".into(),
        };
        let line = moved.said().expect("a newer CLI is worth a line");
        assert!(line.contains("9.9.9"), "{line}");
        assert!(line.contains("known/findings.rs"), "{line}");
        assert!(line.contains("Not a problem"), "{line}");
        // The build they were read off says nothing at all.
        assert_eq!(
            Standing::AsRead {
                version: read_off().into()
            }
            .said(),
            None
        );
    }

    #[test]
    fn being_unable_to_tell_names_the_command_we_will_not_run() {
        let line = Standing::Unknown {
            why: "no package.json".into(),
        }
        .said()
        .expect("worth a line");
        assert!(line.contains("claude --version"), "{line}");
        assert!(line.contains("no package.json"), "{line}");
    }

    /// An npm layout in miniature, the way the shim test builds one.
    fn layout(name: &str, body: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "wf-known-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("a temp directory");
        std::fs::write(dir.join("package.json"), body).expect("the manifest");
        let program = bin.join("claude.exe");
        std::fs::write(&program, b"not really a program").expect("the program");
        (dir, program)
    }

    #[test]
    fn the_version_is_read_out_of_the_package_beside_the_program() {
        let (dir, program) = layout(
            "good",
            r#"{"name":"@anthropic-ai/claude-code","version":"2.1.286"}"#,
        );
        assert_eq!(
            version_beside(&program, "@anthropic-ai/claude-code").as_deref(),
            Ok("2.1.286")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// **Somebody else's version is worse than no version.** A program inside
    /// an unrelated npm tree would otherwise be reported as that tree's build.
    #[test]
    fn a_package_that_is_not_the_one_we_expect_is_not_believed() {
        let (dir, program) = layout("other", r#"{"name":"something-else","version":"1.0.0"}"#);
        let why = version_beside(&program, "@anthropic-ai/claude-code")
            .expect_err("the wrong package says nothing");
        assert!(why.contains("@anthropic-ai/claude-code"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_program_with_nothing_beside_it_is_unknown_rather_than_an_error() {
        let shell = crate::harness::resolve(if cfg!(windows) { "cmd" } else { "sh" })
            .expect("a shell exists");
        assert!(version_beside(&shell, "@anthropic-ai/claude-code").is_err());
    }

    /// A harness with nothing recorded against it never reads a file and never
    /// says anything — which is what keeps a harness a test invented out of
    /// this entirely.
    #[test]
    fn a_harness_with_nothing_recorded_is_not_compared() {
        let mut harness = crate::harness::CLAUDE_CODE;
        harness.id = "something-else";
        assert_eq!(standing(&harness, Path::new("/nowhere")), NOTHING_RECORDED);
        // And the one that is recorded is found by its id.
        assert_eq!(
            package_of(&crate::harness::CLAUDE_CODE),
            Some("@anthropic-ai/claude-code")
        );
    }
}
