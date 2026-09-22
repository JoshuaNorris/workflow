//! A unix domain socket inside a directory only this user can enter.
//!
//! The directory's mode is the boundary, as it is in nebula: `0700`, owned by
//! us, checked rather than assumed when it already exists. A pathname socket
//! outlives a daemon that died, so `bind` first tries to connect — something
//! answering means a live daemon, silence means a stale file to remove.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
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
}

pub fn bind(name: &str) -> io::Result<Listener> {
    let path = Path::new(name);
    if let Some(dir) = path.parent() {
        private_dir(dir)?;
    }
    if path.exists() {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err(already_running());
        }
        fs::remove_file(path)?;
    }
    Ok(Listener {
        inner: UnixListener::bind(path)?,
    })
}

impl Listener {
    pub async fn accept(&mut self) -> io::Result<UnixStream> {
        self.inner.accept().await.map(|(stream, _)| stream)
    }
}

pub async fn connect(name: &str) -> io::Result<UnixStream> {
    UnixStream::connect(name).await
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
