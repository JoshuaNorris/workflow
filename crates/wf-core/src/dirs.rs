//! Where our own files live: the saved tree, the log, and the per-session
//! files an agent is launched with.
//!
//! Twenty lines rather than a crate. The plan reached for `directories`
//! (L2 D-paths) and then spent three paragraphs on what is wrong with it — its
//! repo is archived, and it transplants an XDG-ism onto Windows so you get
//! `%LOCALAPPDATA%\Org\App\data` where a native app would use
//! `%LOCALAPPDATA%\App`. That is the whole of what it was wanted for, so it is
//! written here instead, with the corrections the plan asked for already made:
//! **local** app data on Windows, never roaming, because a domain profile
//! syncing our daemon's state between machines is a bug nobody would look for.
//!
//! Everything is under one directory per instance, so a daemon on a test
//! instance — or a second copy being tried out beside the everyday one — shares
//! no file with any other. `WORKFLOW_DATA_DIR` moves the lot, which is what
//! makes an end-to-end test possible.

use std::path::PathBuf;

use crate::transport::{clean, instance};

/// Everything this machine keeps for every instance.
///
/// `WORKFLOW_DATA_DIR`, else `%LOCALAPPDATA%\workflow` on Windows and
/// `$XDG_DATA_HOME/workflow` — or `~/.local/share/workflow` — elsewhere. The
/// temp directory is the last resort: it is wrong, in that it can be swept, but
/// a daemon that cannot find a home should still start.
pub fn data_dir() -> PathBuf {
    if let Some(set) = non_empty("WORKFLOW_DATA_DIR") {
        return PathBuf::from(set);
    }
    platform_dir()
        .map(|dir| dir.join("workflow"))
        .unwrap_or_else(|| std::env::temp_dir().join("workflow"))
}

/// This instance's own directory: the saved tree, the log, and `agents/`.
pub fn instance_dir() -> PathBuf {
    named_instance_dir(&instance())
}

/// The same, for an instance named rather than read from the environment.
///
/// The name comes from `WORKFLOW_INSTANCE`, which is to say from a person, and
/// it becomes a directory name — so a `/` in it would quietly nest our files a
/// level deeper than everything that looks for them.
fn named_instance_dir(instance: &str) -> PathBuf {
    data_dir().join(clean(instance))
}

/// The tree as it was last saved. Projects and the checkouts under them —
/// never sessions, which do not outlive the daemon that started them.
pub fn state_file() -> PathBuf {
    instance_dir().join("state.json")
}

/// Where a daemon started by the app itself writes what it would have said in
/// a terminal. A daemon started by hand still says it to the terminal.
pub fn log_file() -> PathBuf {
    instance_dir().join("daemon.log")
}

/// `%LOCALAPPDATA%`, or the same place worked out from the profile.
///
/// **Never `%APPDATA%`**, which was the first fallback here and is the roaming
/// directory — the one thing this module says it will not do. A domain profile
/// syncing a daemon's socket state and its checkout ownership between machines
/// is a bug nobody would think to look for. If `LOCALAPPDATA` is missing, the
/// answer is still under the profile, spelled out.
#[cfg(windows)]
fn platform_dir() -> Option<PathBuf> {
    if let Some(local) = non_empty("LOCALAPPDATA") {
        return Some(PathBuf::from(local));
    }
    let profile = non_empty("USERPROFILE")?;
    Some(PathBuf::from(profile).join("AppData").join("Local"))
}

#[cfg(not(windows))]
fn platform_dir() -> Option<PathBuf> {
    if let Some(xdg) = non_empty("XDG_DATA_HOME") {
        return Some(PathBuf::from(xdg));
    }
    non_empty("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
}

fn non_empty(name: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_for_an_instance_is_under_one_directory() {
        let dir = instance_dir();
        assert!(state_file().starts_with(&dir));
        assert!(log_file().starts_with(&dir));
        assert!(dir.starts_with(data_dir()));
    }

    #[test]
    fn an_awkward_instance_name_is_still_one_directory() {
        let dir = named_instance_dir("m2-2 test/x");
        assert_eq!(
            dir.parent(),
            Some(data_dir().as_path()),
            "one level down, not two: {dir:?}"
        );
        assert_eq!(
            dir.file_name().map(|n| n.to_string_lossy().into_owned()),
            Some("m2-2_test_x".to_string())
        );
    }
}
