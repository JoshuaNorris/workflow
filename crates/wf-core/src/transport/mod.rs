//! The local socket (L2 D1): a named pipe on Windows, a unix domain socket
//! elsewhere, and nothing above this module knows which.
//!
//! Both are open to this user alone. On Windows that is an explicit access
//! list on the pipe — the default one lets every local account read it, which
//! is the hole the overview asked to close now rather than at M2.6. On unix it
//! is a socket inside a directory only this user can enter.
//!
//! `bind` is also the single-instance lock: a second daemon's `bind` fails
//! with [`io::ErrorKind::AddrInUse`]. On Windows the pipe itself is the lock,
//! and it vanishes with the process that made it; a unix socket file does
//! not, so there the lock is a `flock`ed file beside it, which does.
//!
//! `WORKFLOW_INSTANCE` picks a different socket, so tests — and a second copy
//! being tried out beside the one in use — never meet the everyday daemon.

use std::io;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub use unix::{address, bind, connect, ClientStream, Listener, ServerStream};
#[cfg(windows)]
pub use windows::{address, bind, connect, ClientStream, Listener, ServerStream};

/// Which daemon: `WORKFLOW_INSTANCE`, or `default`.
pub fn instance() -> String {
    std::env::var("WORKFLOW_INSTANCE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".to_string())
}

/// What a second daemon is told.
pub fn already_running() -> io::Error {
    io::Error::new(
        io::ErrorKind::AddrInUse,
        "a daemon is already running for this user and instance",
    )
}

/// Letters, digits, `-` and `_` only: the name ends up in a pipe name or a
/// file name, and neither wants a user name's spaces or backslashes.
pub(crate) fn clean(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_cleaned_for_a_pipe_or_a_path() {
        assert_eq!(clean("Josh Norris\\x"), "Josh_Norris_x");
        assert_eq!(clean("m3-5_test"), "m3-5_test");
    }

    #[tokio::test]
    async fn a_client_reaches_the_listener_and_a_second_listener_is_refused() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let name = address(&format!("transport-test-{}", std::process::id()));
        let mut listener = bind(&name).unwrap();
        assert_eq!(
            bind(&name).err().map(|e| e.kind()),
            Some(io::ErrorKind::AddrInUse),
            "the listener is the lock"
        );

        let accepted = tokio::spawn(async move {
            let mut server = listener.accept().await.unwrap();
            server.write_all(b"hi").await.unwrap();
            // Keep the listener alive until the client has read.
            let mut end = [0u8; 1];
            let _ = server.read(&mut end).await;
            drop(listener);
        });
        let mut client = connect(&name).await.unwrap();
        let mut got = [0u8; 2];
        client.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hi");
        drop(client);
        accepted.await.unwrap();
    }
}
