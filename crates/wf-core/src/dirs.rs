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
//!
//! **And this module says who may enter it** (T38). Knowing where our files go
//! is half of it; the other half is that a directory of ours is ours alone, and
//! until 2026-09-30 only the socket directory had that. [`private_dir`] is the
//! one place that makes a directory of ours, and every site that makes part of
//! this tree — the log, the store, an agent's settings, the copy we keep of the
//! CLI's config — comes through it.

use std::io;
use std::path::{Path, PathBuf};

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

/// Make a directory of ours, and be sure it is ours alone.
///
/// **This is the boundary, and until T38 it was the socket directory's
/// boundary and nothing else's.** Everywhere else made its own part of the
/// tree with a bare `create_dir_all`, which takes the ambient umask — `0022`
/// on a stock Ubuntu — so on a real Linux box the instance directory was
/// `0755` and everything in it `0644`, including `agents/hooks-<id>.json`,
/// which carries the bearer token that is the only thing standing between
/// another local account and an agent's status.
///
/// Three things on unix, and the first on its own would not have been enough:
///
/// * **made `0700`**, rather than made and then narrowed, so there is no
///   instant in which it is open;
/// * **refused if it belongs to somebody else.** A directory we do not own is
///   not ours to repair, and writing a token into one would be the defect
///   rather than the fix;
/// * **narrowed if it is already there and too open**, which `create_dir_all`
///   never does — a directory keeps the mode of the run that made it, and
///   every run before this one made it `0755`.
///
/// The last of those is why it walks back up as well: the instance directory
/// of a machine that has run this app before is already there, and whichever
/// of the three writers happens to go first would otherwise narrow its own
/// directory and leave the one above it open. It stops at [`data_dir`], which
/// is the root of what we made; `~/.local/share` is not ours to narrow.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    private_tree(&data_dir(), dir)
}

/// The same, with the root of our tree named rather than looked up — so a test
/// can watch the walking without moving the real one.
fn private_tree(root: &Path, dir: &Path) -> io::Result<()> {
    ours_alone(dir)?;
    let mut above = dir.parent();
    while let Some(parent) = above.filter(|above| above.starts_with(root)) {
        ours_alone(parent)?;
        above = parent.parent();
    }
    Ok(())
}

#[cfg(unix)]
fn ours_alone(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let about = std::fs::metadata(dir)?;
    if about.uid() != uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} belongs to another user", dir.display()),
        ));
    }
    if about.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// On Windows the boundary is an ACL and we inherit it.
///
/// The tree is under `%LOCALAPPDATA%`, which carries a user-only entry that
/// everything created beneath it inherits, so a directory made here is already
/// closed to other accounts — which is exactly why no amount of testing on the
/// Windows desk could have found T38. There is nothing to set and nothing to
/// check, and this says so rather than leaving a reader to wonder which half
/// of the unix version was forgotten.
#[cfg(not(unix))]
fn ours_alone(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

/// Create a file of ours that nobody else can read, truncated and empty, and
/// hand back the handle before anything is written into it.
///
/// For the one file where the directory is not the whole answer:
/// `agents/hooks-<id>.json` is a credential rather than information, and it is
/// handed to a child process by path — so anything that comes to hold that
/// path should still find a file only this account can open.
///
/// The mode is set on the empty file rather than after the write, so the token
/// is never in a file anybody else could open, and it is set a second time
/// because `mode` on the open applies only to a file that open *creates*: one
/// an earlier run left behind keeps the `0644` it was made with, and those are
/// precisely the files T38 is about.
#[cfg(unix)]
pub fn private_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// The same on Windows, where the inherited ACL has already said it.
#[cfg(not(unix))]
pub fn private_file(path: &Path) -> io::Result<std::fs::File> {
    std::fs::File::create(path)
}

/// Who we are, for the one platform on which that is a number.
#[cfg(unix)]
pub(crate) fn uid() -> u32 {
    // SAFETY: geteuid cannot fail and touches no memory of ours.
    unsafe { libc::geteuid() }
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

    /// The modes, which are the whole of T38 and mean nothing on Windows —
    /// where the inherited ACL says it instead and there is no number to read.
    #[cfg(unix)]
    mod unix {
        use super::super::*;
        use std::os::unix::fs::PermissionsExt;

        fn somewhere(name: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!("wf-dirs-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            dir
        }

        fn mode(path: &Path) -> u32 {
            std::fs::metadata(path)
                .expect("something at that path")
                .permissions()
                .mode()
                & 0o777
        }

        /// What the ambient umask would have given us, which is what every
        /// run before this one did give us: readable by every account on the
        /// machine.
        fn wide_open(dir: &Path) {
            std::fs::create_dir_all(dir).expect("a directory");
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
                .expect("the mode a bare create_dir_all leaves");
        }

        #[test]
        fn a_directory_we_make_is_ours_alone() {
            let root = somewhere("fresh");
            let dir = root.join("instance").join("agents");
            private_tree(&root, &dir).expect("a directory of ours");
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&root.join("instance")), 0o700, "and the one above it");
        }

        #[test]
        fn one_that_is_already_there_and_too_open_is_narrowed() {
            // `create_dir_all` never touches the mode of a directory that
            // exists, so creating it `0700` is not on its own enough: every
            // machine that has run this app before already has a `0755` one.
            let root = somewhere("existing");
            let dir = root.join("instance");
            wide_open(&dir);
            private_tree(&root, &dir).expect("a directory of ours");
            assert_eq!(mode(&dir), 0o700);
        }

        #[test]
        fn so_is_the_tree_above_it_as_far_as_our_own_root() {
            // Three writers make three different parts of this tree and any
            // of them can be first. Narrowing only the leaf would leave
            // whichever directory the one before it made still open.
            let root = somewhere("above");
            let dir = root.join("instance").join("agents");
            wide_open(&root);
            wide_open(&root.join("instance"));
            private_tree(&root, &dir).expect("a directory of ours");
            for each in [&dir, &root.join("instance"), &root] {
                assert_eq!(mode(each), 0o700, "{}", each.display());
            }
        }

        #[test]
        fn nothing_above_our_root_is_touched() {
            // `~/.local/share` is not ours to narrow, and neither is the
            // temp directory this test is standing in.
            let root = somewhere("stop");
            let before = mode(root.parent().expect("the temp directory"));
            private_tree(&root, &root.join("instance")).expect("a directory of ours");
            assert_eq!(mode(root.parent().expect("the temp directory")), before);
        }

        #[test]
        fn a_file_of_ours_is_shut_before_anything_is_written_into_it() {
            use std::io::Write;

            let dir = somewhere("file");
            private_tree(&dir, &dir).expect("a directory of ours");
            let path = dir.join("hooks-1.json");
            // The one an earlier run left behind, in the open, which the
            // `mode` on the open would not fix by itself.
            std::fs::write(&path, b"old").expect("a file from an earlier run");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
                .expect("the mode it would have had");
            let mut file = private_file(&path).expect("a file of ours");
            assert_eq!(mode(&path), 0o600, "shut while it is still empty");
            file.write_all(b"the token").expect("the contents");
            assert_eq!(mode(&path), 0o600);
            assert_eq!(
                std::fs::read_to_string(&path).expect("the file"),
                "the token",
                "and what was there before is gone"
            );
        }
    }
}
