//! The wire's fingerprint: a hash of the files that define it.
//!
//! L2 D2 wants the handshake to compare builds rather than a version someone
//! remembers to bump, and nebula's counter reached 40. Both binaries link this
//! crate, so hashing the files the messages are defined in gives them the same
//! number exactly when they speak the same wire — and a different one the moment
//! either is rebuilt against a changed message.

use std::fs;

const WIRE: &[&str] = &[
    "src/proto.rs",
    "src/proto/carry.rs",
    "src/proto/time.rs",
    "src/screen.rs",
    "src/codec.rs",
    "src/status.rs",
];

fn main() {
    // FNV-1a: a fixed, dependency-free hash. `DefaultHasher` is not promised to
    // be stable across compiler releases, and this number crosses processes.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for path in WIRE {
        println!("cargo:rerun-if-changed={path}");
        // Line endings are normalised so a checkout's settings cannot split one
        // build into two fingerprints.
        let body = fs::read_to_string(path)
            .expect("a wire file")
            .replace("\r\n", "\n");
        for byte in body.bytes() {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=WF_WIRE_FINGERPRINT={hash}");
}
