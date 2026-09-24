//! A unix domain socket inside a directory only this user can enter.
//!
//! The directory's mode is the boundary, as it is in nebula: `0700`, owned by
//! us, checked rather than assumed when it already exists.
//!
//! The lock is a `flock`ed file beside the socket (L2 D4's unix half), not
//! the socket itself. A pathname socket outlives a daemon that died, so the
//! socket alone cannot say whether a daemon is live; the first cut here
//! answered that by connecting to it, and every such probe left one dead
//! connection in a live daemon's queue — which is how the transport test
//! failed the first time it ever ran on Linux. The kernel drops a `flock` with
//! the process that took it, so holding the lock proves the daemon is live,
//! and a socket file found without it is stale by definition and removed.

use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

use super::{already_running, clean};

pub type ServerStream = UnixStream;
pub type ClientStream = UnixStream;

/// `$XDG_RUNTIME_DIR/workflow/<instance>.sock`, which is per-user already; or
/// a `workflow-<uid>` directory under the temp dir when there is no runtime
/// directory, as on macOS.
pub fn address(instance: &str) -> String {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(runtime) if !runtime.is_empty() => PathBuf::from(runtime).join("workflow"),
        _ => std::env::temp_dir().join(format!("workflow-{}", uid())),
    };
    dir.join(format!("{}.sock", clean(instance)))
        .to_string_lossy()
        .into_owned()
}

pub struct Listener {
    inner: UnixListener,
    path: PathBuf,
    /// Held open for as long as the listener lives: closing it is what
    /// releases the lock.
    _lock: File,
}

pub fn bind(name: &str) -> io::Result<Listener> {
    let path = Path::new(name);
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    let lock = take_lock(&path.with_extension("lock"))?;
    // Ours now, so whatever is at the socket path belongs to nobody.
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    Ok(Listener {
        inner: UnixListener::bind(path)?,
        path: path.to_path_buf(),
        _lock: lock,
    })
}

impl Listener {
    pub async fn accept(&mut self) -> io::Result<UnixStream> {
        self.inner.accept().await.map(|(stream, _)| stream)
    }
}

impl Drop for Listener {
    /// Tidiness rather than correctness: `bind` copes with the file being left
    /// behind, but a daemon that stopped cleanly should not leave one.
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub async fn connect(name: &str) -> io::Result<UnixStream> {
    UnixStream::connect(name).await
}

/// The lock file, open and exclusively ours — or [`already_running`] if
/// another process holds it. Never blocks: a daemon that finds the lock taken
/// has its answer.
fn take_lock(path: &Path) -> io::Result<File> {
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    // SAFETY: flock takes a descriptor we own and touches no memory of ours.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(file);
    }
    let e = io::Error::last_os_error();
    if e.kind() == io::ErrorKind::WouldBlock {
        Err(already_running())
    } else {
        Err(e)
    }
}

fn private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let meta = fs::metadata(dir)?;
    if meta.uid() != uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} belongs to another user", dir.display()),
        ));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

fn uid() -> u32 {
    // SAFETY: geteuid cannot fail and touches no memory of ours.
    unsafe { libc::geteuid() }
}
