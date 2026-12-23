//! Telling the CLI that a checkout **we made ourselves** is one to trust.
//!
//! A directory Claude Code has not seen before opens with *"Is this a project
//! you created or one you trust?"*, `No, exit` selected, and nothing is
//! reported until somebody answers it. Every worktree this app cuts is a new
//! directory, so that question is the first thing a person meets after "new
//! task" — the row says the agent has started and the agent has done nothing.
//! That is T3, and it is the one place on the path from "start a task" to "it
//! is working" where the app stops dead.
//!
//! **This is the first time the app writes into a file the CLI owns**, which
//! L4 D4 otherwise forbids. Josh decided it on 2026-09-24, and the decision is
//! narrower than the rule it bends:
//!
//! * D4 forbids writing *hooks* into the user's settings, because that is a
//!   clobber-avoidance protocol with an uninstall story attached. This writes
//!   one boolean about one directory, and the CLI's own error message names it
//!   as the alternative to answering by hand: *"set
//!   `projects[<path>].hasTrustDialogAccepted: true` in …"*.
//! * It happens **only for a checkout we cut**, at the moment we cut it, before
//!   anything is running in it. A directory a person pointed us at is theirs,
//!   and is never touched.
//! * Nothing is ever created. A config file that is not there is left not
//!   there: an app that invents the CLI's config is an app guessing at
//!   onboarding state it knows nothing about.
//!
//! **Which file.** `CLAUDE_CONFIG_DIR` moves it, and on this machine it is
//! moved — one config directory per account signed in. Writing to the home
//! copy while the CLI reads an account copy would leave the dialog exactly
//! where it was, having edited somebody's file for nothing. So the same
//! variable is read here, and the child inherits our environment, so the file
//! we write is the file it reads.
//!
//! **How the key is spelled.** The CLI resolves the directory and, on Windows,
//! replaces every backslash with a forward slash — so its own config holds
//! `C:/Users/Josh/Desktop/Workflow`. A key spelled the Windows way matches
//! nothing, silently: the app would behave exactly as it does today, having
//! written into somebody's file for no benefit.
//!
//! **All of that was watched rather than reasoned about** (2026-09-24, CLI
//! v2.1.282). A throwaway repository, a worktree cut from it, and the CLI
//! started under our own pseudoconsole three times with nothing else changed:
//!
//! 1. Nothing written — the worktree opens on *"Quick safety check: Is this a
//!    project you created or one you trust?"* with `No, exit` first. T3 was an
//!    inference until here; it is an observation now.
//! 2. The worktree's own key marked — it opens straight at its prompt, with
//!    `accept edits on`.
//! 3. The worktree's key removed and the **repository's** marked instead — it
//!    opens straight at its prompt as well. Trust reaches a worktree from the
//!    repository it was cut from.
//!
//! All three are recorded against that build in [`crate::known`], with what a
//! person sees if any of them has stopped being true (T22) — because every way
//! of being wrong here fails the same silent way: the dialog appears anyway,
//! having edited somebody's file for nothing.
//!
//! The third is why [`accept`] takes the repository as well: when the person
//! has ever run the CLI in their own repository, which is the ordinary case,
//! the answer is already there and this writes **nothing at all**. The app
//! touches a file it does not own only when there is no other way to start.

use std::io;
use std::path::{Path, PathBuf};

/// What happened, in enough detail that the daemon's log is worth reading.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Accepted {
    /// Written. The CLI will not ask about this directory.
    Written { key: String, config: PathBuf },
    /// It already said so. Nothing was written — which is also what the CLI's
    /// own updater does with this case.
    Already { key: String },
    /// Turned off by hand.
    Declined,
    /// No config file to edit, so nothing was edited. The dialog will appear
    /// and a person will answer it once, as they do today.
    NoConfig { looked_at: Option<PathBuf> },
    /// There is a file and we could not read it as JSON. **Never overwritten**:
    /// it is not ours, and a person who hand-edited it into a syntax error
    /// should find it as they left it.
    Unreadable { config: PathBuf, why: String },
}

impl Accepted {
    /// One line for the daemon's log, said the way a person reads a log: what
    /// happened to whose file, or why nothing did.
    pub fn said(&self) -> String {
        match self {
            Accepted::Written { key, config } => {
                format!("trusted {key} in {}", config.display())
            }
            Accepted::Already { key } => format!("{key} was already trusted"),
            Accepted::Declined => "WORKFLOW_TRUST is off; the CLI will ask".to_string(),
            Accepted::NoConfig {
                looked_at: Some(at),
            } => format!(
                "no CLI config at {}; the CLI will ask once and a person answers",
                at.display()
            ),
            Accepted::NoConfig { looked_at: None } => {
                "cannot tell where the CLI keeps its config; it will ask".to_string()
            }
            Accepted::Unreadable { config, why } => {
                format!("left {} alone ({why}); the CLI will ask", config.display())
            }
        }
    }
}

/// `WORKFLOW_TRUST=off` puts the dialog back. The escape hatch for the one
/// thing here that touches a file we do not own.
pub fn allowed() -> bool {
    !matches!(
        std::env::var("WORKFLOW_TRUST")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "0" | "off" | "no" | "false"
    )
}

/// The file the CLI keeps this in: `<CLAUDE_CONFIG_DIR>/.claude.json`, else the
/// home directory's copy.
///
/// The CLI refuses a `CLAUDE_CONFIG_DIR` that is not absolute, and so does
/// this: a relative one resolved against *our* working directory would name a
/// different file than it names for the child.
pub fn config_file() -> Option<PathBuf> {
    if let Some(dir) = non_empty("CLAUDE_CONFIG_DIR") {
        let dir = PathBuf::from(dir);
        return dir.is_absolute().then(|| dir.join(".claude.json"));
    }
    home().map(|home| home.join(".claude.json"))
}

/// Where the CLI thinks home is, for the rest of this crate.
pub fn home_dir() -> Option<PathBuf> {
    home()
}

/// Where the CLI thinks home is. Node's `os.homedir()` is `USERPROFILE` on
/// Windows and `HOME` elsewhere; the other is a fallback rather than ignored,
/// because a shell that sets only one is ordinary on this machine.
fn home() -> Option<PathBuf> {
    let first = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let second = if cfg!(windows) { "HOME" } else { "USERPROFILE" };
    non_empty(first)
        .or_else(|| non_empty(second))
        .map(PathBuf::from)
}

fn non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// A directory, spelled the way the CLI's config spells one.
///
/// Resolved if it can be — the CLI resolves too, and a path with a `..` in it
/// or reached through a junction would otherwise be a key that never matches.
/// Windows' verbatim prefix goes, because the CLI's keys do not carry one.
pub fn key_for(dir: &Path) -> String {
    let full = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let text = full.to_string_lossy();
    let text = match text.strip_prefix(r"\\?\") {
        // `\\?\UNC\server\share` is not a path anything else understands, so it
        // keeps its prefix rather than becoming nonsense.
        Some(rest) if !rest.starts_with("UNC\\") => rest.to_string(),
        _ => text.into_owned(),
    };
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text
    }
}

/// Say that `dir` is trusted, in whichever config the CLI we launch will read.
///
/// `answered_by` names the directories whose trust the CLI would accept on
/// `dir`'s behalf — in practice the repository the worktree was cut from. If
/// one of them already says yes, nothing is written, because nothing needs to
/// be: the CLI will not ask. That is the common case for a person's own
/// repository, and it is the difference between an app that edits somebody's
/// config once in a while and one that edits it on every task.
///
/// `backups` is a directory of **ours** — the original is copied there before
/// anything is written, so the first time this app edits a file it does not own
/// there is a copy of what was there. A copy in their config directory would be
/// litter in a place we are already trespassing in.
pub fn accept(dir: &Path, answered_by: &[PathBuf], backups: Option<&Path>) -> io::Result<Accepted> {
    if !allowed() {
        return Ok(Accepted::Declined);
    }
    let Some(config) = config_file() else {
        return Ok(Accepted::NoConfig { looked_at: None });
    };
    accept_in(&config, dir, answered_by, backups)
}

/// The same, with the config named rather than found.
///
/// Public so that a test can point it at a file of its own: everything below
/// this line is the part worth testing, and a test that reached the real config
/// would be a test that edits the machine it runs on.
pub fn accept_in(
    config: &Path,
    dir: &Path,
    answered_by: &[PathBuf],
    backups: Option<&Path>,
) -> io::Result<Accepted> {
    let text = match std::fs::read_to_string(config) {
        Ok(text) => text,
        // Not there is not an error: the CLI has never run as this user, and
        // inventing its config is worse than letting it ask once.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Accepted::NoConfig {
                looked_at: Some(config.to_path_buf()),
            })
        }
        Err(e) => return Err(e),
    };
    let unreadable = |why: String| {
        Ok(Accepted::Unreadable {
            config: config.to_path_buf(),
            why,
        })
    };
    let mut document: serde_json::Value = match serde_json::from_str(&text) {
        Ok(value @ serde_json::Value::Object(_)) => value,
        Ok(_) => return unreadable("it is not a JSON object".to_string()),
        Err(e) => return unreadable(e.to_string()),
    };

    let key = key_for(dir);
    if let Some(already) = std::iter::once(dir)
        .chain(answered_by.iter().map(PathBuf::as_path))
        .map(key_for)
        .find(|key| trusted(&document, key))
    {
        return Ok(Accepted::Already { key: already });
    }
    if let Err(why) = mark(&mut document, &key) {
        return unreadable(why);
    }

    if let Some(backups) = backups {
        keep_a_copy(backups, &text)?;
    }
    write(config, &document)?;
    Ok(Accepted::Written {
        key,
        config: config.to_path_buf(),
    })
}

/// Change the CLI's config the way [`accept_in`] does, for something else of
/// ours that belongs in it (M3.31: the tools an agent can use). `edit` says
/// whether there was anything to change; if not, nothing is written, and if it
/// fails the file is as it was. Whether it was written.
pub fn change(
    config: &Path,
    backups: &Path,
    edit: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<bool, String>,
) -> io::Result<bool> {
    let about = |why: String| io::Error::other(format!("{}: {why}", config.display()));
    let text = std::fs::read_to_string(config)?;
    let mut document: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| about(e.to_string()))?;
    let root = document
        .as_object_mut()
        .ok_or_else(|| about("it is not a JSON object".to_string()))?;
    if !edit(root).map_err(about)? {
        return Ok(false);
    }
    keep_a_copy(backups, &text)?;
    write(config, &document)?;
    Ok(true)
}

/// Set the one field, **merging** rather than replacing. Whatever else the CLI
/// keeps about a directory — allowed tools, MCP servers it has been told about
/// — is not ours to drop, even on a key we expect to be new.
fn mark(document: &mut serde_json::Value, key: &str) -> Result<(), String> {
    let root = document
        .as_object_mut()
        .ok_or_else(|| "it is not a JSON object".to_string())?;
    let projects = root
        .entry("projects")
        .or_insert_with(|| serde_json::Value::Object(Default::default()));
    let projects = projects
        .as_object_mut()
        .ok_or_else(|| "`projects` is not a JSON object".to_string())?;
    let entry = projects
        .entry(key.to_string())
        .or_insert_with(|| serde_json::Value::Object(Default::default()));
    let entry = entry
        .as_object_mut()
        .ok_or_else(|| format!("`projects[{key}]` is not a JSON object"))?;
    entry.insert(
        "hasTrustDialogAccepted".to_string(),
        serde_json::Value::Bool(true),
    );
    Ok(())
}

/// Whether the config says this exact directory is trusted.
///
/// One key at a time, and the caller says which keys to try. Copying the CLI's
/// own search — it walks up from the directory towards its repository, and it
/// resolves a worktree to the repository that owns it — would be copying
/// somebody else's logic into here, where it would rot silently. Asking about
/// the two directories we actually know about gets the same answer, and being
/// wrong costs one redundant write rather than a wrong one.
fn trusted(document: &serde_json::Value, key: &str) -> bool {
    document["projects"][key]["hasTrustDialogAccepted"] == serde_json::Value::Bool(true)
}

/// A copy of the file as it was, named so a person can tell which is which.
///
/// The directory is ours (T38) — it is under this daemon's own state — and
/// what lands in it is a copy of somebody's CLI config, which is theirs.
fn keep_a_copy(dir: &Path, text: &str) -> io::Result<()> {
    wf_core::dirs::private_dir(dir)?;
    let when = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default();
    std::fs::write(dir.join(format!("claude-{when}.json")), text)
}

/// A temporary file beside the real one, flushed, then a rename over it — the
/// same shape as our own store, and for the same reason.
///
/// The CLI rewrites this file constantly while it runs, and neither of us takes
/// a lock, so a write of ours can still lose one of its writes. What a rename
/// buys is that it can only ever lose a *whole* write: nobody reads half a
/// document, and the window is the moment between our read and our rename
/// rather than the time it takes to put 120KB on a disk.
fn write(config: &Path, document: &serde_json::Value) -> io::Result<()> {
    use std::io::Write;
    let text = serde_json::to_string_pretty(document).map_err(io::Error::other)?;
    let tmp = config.with_extension("json.wf-new");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    match std::fs::rename(&tmp, config) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of its own, emptied first.
    fn somewhere(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wf-trust-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a directory");
        dir
    }

    /// A config file with whatever is given in it.
    fn a_config(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join(".claude.json");
        std::fs::write(&path, body).expect("a config");
        path
    }

    fn read(path: &Path) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(path).expect("the config")).expect("JSON")
    }

    #[test]
    fn a_key_is_spelled_the_way_the_cli_spells_one() {
        // The CLI resolves the directory and, on Windows, forward-slashes it.
        // Its own config on this machine holds `C:/Users/Josh/Desktop/Workflow`
        // — a backslash key would match nothing and say nothing about it.
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let key = key_for(here);
        assert!(!key.contains('\\'), "{key}");
        assert!(!key.starts_with(r"\\?\"), "{key}");
        assert!(key.ends_with("wf-agent"), "{key}");
    }

    #[test]
    fn a_directory_that_is_not_there_still_has_a_key() {
        // Asked before the checkout exists, or after it has gone: a key rather
        // than a panic, and one that still names the path we were given.
        let missing = std::env::temp_dir().join("wf-trust-no-such-directory");
        let key = key_for(&missing);
        assert!(key.contains("wf-trust-no-such-directory"), "{key}");
    }

    #[test]
    fn the_one_field_is_set_and_nothing_else_is_touched() {
        let dir = somewhere("merge");
        let config = a_config(
            &dir,
            r#"{"numStartups":41,"projects":{"C:/other":{"allowedTools":["Bash"]}}}"#,
        );
        let what = accept_in(&config, &dir, &[], None).expect("a write");
        assert!(matches!(what, Accepted::Written { .. }), "{what:?}");

        let after = read(&config);
        assert_eq!(after["numStartups"], 41, "the rest of the file is theirs");
        assert_eq!(
            after["projects"]["C:/other"]["allowedTools"][0], "Bash",
            "another directory's settings are theirs too"
        );
        assert_eq!(
            after["projects"][key_for(&dir)]["hasTrustDialogAccepted"],
            serde_json::Value::Bool(true)
        );
    }

    #[test]
    fn an_entry_that_is_already_there_keeps_what_it_had() {
        let dir = somewhere("keep");
        let key = key_for(&dir);
        let config = a_config(
            &dir,
            &format!(
                r#"{{"projects":{{"{key}":{{"allowedTools":["Read"],"hasTrustDialogAccepted":false}}}}}}"#
            ),
        );
        let what = accept_in(&config, &dir, &[], None).expect("a write");
        assert!(matches!(what, Accepted::Written { .. }), "{what:?}");
        let after = read(&config);
        assert_eq!(after["projects"][&key]["allowedTools"][0], "Read");
        assert_eq!(
            after["projects"][&key]["hasTrustDialogAccepted"],
            serde_json::Value::Bool(true)
        );
    }

    #[test]
    fn saying_it_twice_writes_once() {
        let dir = somewhere("twice");
        let config = a_config(&dir, r#"{"projects":{}}"#);
        assert!(matches!(
            accept_in(&config, &dir, &[], None).expect("a write"),
            Accepted::Written { .. }
        ));
        let written = std::fs::metadata(&config).expect("the config").len();

        let what = accept_in(&config, &dir, &[], None).expect("nothing to do");
        assert!(matches!(what, Accepted::Already { .. }), "{what:?}");
        assert_eq!(
            std::fs::metadata(&config).expect("the config").len(),
            written,
            "a second ask rewrites nothing"
        );
    }

    #[test]
    fn a_file_we_cannot_read_is_left_exactly_as_it_is() {
        let dir = somewhere("broken");
        let config = a_config(&dir, "{ this is not json");
        let what = accept_in(&config, &dir, &[], None).expect("no error, a verdict");
        assert!(matches!(what, Accepted::Unreadable { .. }), "{what:?}");
        assert_eq!(
            std::fs::read_to_string(&config).expect("still there"),
            "{ this is not json",
            "a file we could not read is not a file we may write"
        );
    }

    #[test]
    fn a_projects_entry_of_the_wrong_shape_is_left_alone_too() {
        let dir = somewhere("shape");
        let config = a_config(&dir, r#"{"projects":"not a map"}"#);
        let what = accept_in(&config, &dir, &[], None).expect("a verdict");
        assert!(matches!(what, Accepted::Unreadable { .. }), "{what:?}");
        assert_eq!(
            read(&config)["projects"],
            serde_json::Value::String("not a map".into())
        );
    }

    #[test]
    fn a_config_that_is_not_there_is_not_created() {
        let dir = somewhere("absent");
        let config = dir.join(".claude.json");
        let what = accept_in(&config, &dir, &[], None).expect("a verdict");
        assert!(matches!(what, Accepted::NoConfig { .. }), "{what:?}");
        assert!(!config.exists(), "we do not invent the CLI's config");
    }

    #[test]
    fn the_original_is_kept_before_anything_is_written() {
        let dir = somewhere("backup");
        let before = r#"{"numStartups":1,"projects":{}}"#;
        let config = a_config(&dir, before);
        let backups = dir.join("backups");

        accept_in(&config, &dir, &[], Some(&backups)).expect("a write");

        let kept: Vec<_> = std::fs::read_dir(&backups)
            .expect("the backup directory")
            .filter_map(Result::ok)
            .collect();
        assert_eq!(kept.len(), 1, "one copy of what was there");
        assert_eq!(
            std::fs::read_to_string(kept[0].path()).expect("the copy"),
            before
        );
        assert_ne!(
            std::fs::read_to_string(&config).expect("the config"),
            before,
            "and the real one moved on"
        );
    }

    #[test]
    fn a_repository_that_is_already_trusted_answers_for_its_worktree() {
        // Watched on 2026-09-24: a worktree whose *repository* is marked opens
        // straight at its prompt. So the ordinary case — a person's own
        // repository, which they have run the CLI in — writes nothing at all.
        let dir = somewhere("covered");
        let repo = dir.join("repo");
        let worktree = dir.join("worktree");
        std::fs::create_dir_all(&repo).expect("a repository");
        std::fs::create_dir_all(&worktree).expect("a worktree");
        let config = a_config(
            &dir,
            &format!(
                r#"{{"projects":{{"{}":{{"hasTrustDialogAccepted":true}}}}}}"#,
                key_for(&repo)
            ),
        );
        let before = std::fs::read_to_string(&config).expect("the config");

        let what =
            accept_in(&config, &worktree, std::slice::from_ref(&repo), None).expect("a verdict");
        assert_eq!(
            what,
            Accepted::Already {
                key: key_for(&repo)
            }
        );
        assert_eq!(
            std::fs::read_to_string(&config).expect("the config"),
            before,
            "nothing needed writing, so nothing was written"
        );

        // And without being told about the repository, it writes — which is
        // the case where the person has never opened the CLI there.
        let what = accept_in(&config, &worktree, &[], None).expect("a write");
        assert!(matches!(what, Accepted::Written { .. }), "{what:?}");
    }

    #[test]
    fn nothing_is_left_beside_their_config() {
        let dir = somewhere("tidy");
        let config = a_config(&dir, r#"{"projects":{}}"#);
        accept_in(&config, &dir, &[], None).expect("a write");
        let beside: Vec<String> = std::fs::read_dir(&dir)
            .expect("the directory")
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(beside, vec![".claude.json".to_string()], "{beside:?}");
    }
}
