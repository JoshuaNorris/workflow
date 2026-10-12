//! `wf-daemon relay`: this machine's daemon socket, on stdin and stdout.
//!
//! What a client on another machine dials (M3.21). The app on the laptop runs
//! `ssh <host> wf-daemon relay`, and the ssh child's stdin and stdout are then
//! a connection to the daemon on the host, byte for byte — the handshake, the
//! snapshot, the screens. The relay understands none of it: it connects, pumps
//! both ways, and stops when either side closes.
//!
//! It never binds, never starts a daemon and never touches the store, so it is
//! safe to run beside a daemon that is serving, which is the only time it is
//! any use. Nothing answering is said on stderr, which is what the app shows
//! as the reason the host is unreachable.

use std::io;

use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};

use wf_core::transport;

/// Connect to the daemon at `address` and relay `input` to it and its answers
/// to `output` until one side is done.
///
/// A failure to connect is returned with the words the app will show: the
/// address, and what went wrong in plain terms.
pub async fn relay<I, O>(address: &str, mut input: I, mut output: O) -> io::Result<()>
where
    I: AsyncRead + Unpin,
    O: AsyncWrite + Unpin,
{
    let stream = transport::connect(address)
        .await
        .map_err(|e| io::Error::new(e.kind(), unreachable(address, &e)))?;
    let (mut from_daemon, mut to_daemon) = tokio::io::split(stream);
    let upstream = async {
        let copied = tokio::io::copy(&mut input, &mut to_daemon).await;
        // The client is done talking; the daemon hears it as the end of the
        // connection, which is how a client leaving looks from there.
        let _ = to_daemon.shutdown().await;
        copied
    };
    let downstream = async {
        let copied = tokio::io::copy(&mut from_daemon, &mut output).await;
        let _ = output.flush().await;
        copied
    };
    // Either side closing ends the relay. The daemon closing first is the
    // usual way: it refused the handshake, or it was stopped.
    tokio::select! {
        r = upstream => r.map(|_| ()),
        r = downstream => r.map(|_| ()),
    }
}

/// Why nothing answered, as a person on the other machine needs to read it.
fn unreachable(address: &str, e: &io::Error) -> String {
    let why = match e.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
            "the Workflow daemon is not running".to_string()
        }
        io::ErrorKind::PermissionDenied => "the daemon's socket belongs to someone else".into(),
        _ => e.to_string(),
    };
    format!("{why} ({address})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nothing_listening_is_said_in_words_with_the_address() {
        let address = transport::address(&format!("relay-nobody-{}", std::process::id()));
        let err = relay(&address, tokio::io::empty(), tokio::io::sink())
            .await
            .expect_err("nothing is listening");
        let said = err.to_string();
        assert!(said.contains("not running"), "{said}");
        assert!(said.contains(&address), "{said}");
    }
}
