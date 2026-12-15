//! What the daemon and its clients say to each other, and how.
//!
//! * [`proto`] — the messages, and the entities they carry.
//! * [`screen`] — a session's screen as it travels: rows of cells, sent when
//!   they change. The emulator runs in the daemon (L1 D3); a client only ever
//!   draws what it is sent.
//! * [`status`] — the status strings a session row may carry.
//! * [`clock`] — the time, and where this machine's days begin.
//! * [`codec`] — length-prefixed MessagePack frames (L2 D2).
//! * [`dirs`] — where our own files live, per instance.
//! * [`links`] — which projects on different machines are copies of one.
//! * [`transport`] — the local socket: a named pipe on Windows, a unix socket
//!   elsewhere, each open to this user alone (L2 D1).
//!
//! Nothing here knows about a terminal, a PTY, or a UI.

pub mod clock;
pub mod codec;
pub mod dirs;
pub mod links;
pub mod proto;
pub mod screen;
pub mod status;
pub mod transport;

/// Both ends compare this in the handshake. It is a hash of the files that
/// define the wire, taken at build time, so it changes exactly when the wire
/// may have — see `build.rs`.
pub const WIRE_FINGERPRINT: u64 = parse(env!("WF_WIRE_FINGERPRINT"));

const fn parse(digits: &str) -> u64 {
    let bytes = digits.as_bytes();
    let mut value: u64 = 0;
    let mut i = 0;
    while i < bytes.len() {
        value = value * 10 + (bytes[i] - b'0') as u64;
        i += 1;
    }
    value
}
