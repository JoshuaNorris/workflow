//! Session ids and hook tokens.
//!
//! Both want unguessable bits and neither wants a dependency. `RandomState` is
//! the standard library's own randomness — it is what seeds `HashMap`'s hasher
//! so that a remote caller cannot force collisions, and the OS seeds it. Hashing
//! a constant with a fresh one yields bits nobody outside the process can
//! predict.
//!
//! **What this is not:** a cryptographic generator. Within a thread, std keeps
//! one seed and varies a counter, so successive draws share their entropy. For a
//! loopback bearer token that lives as long as one session, and for a UUID that
//! only has to be unique on this machine, that is the right amount of
//! machinery. If either ever needs more, this is one file to replace.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

fn bits() -> u64 {
    // The value hashed is irrelevant; the freshly seeded keys are the random
    // part.
    RandomState::new().hash_one(0u64)
}

/// 128 bits as lower-case hex: what a hook POST carries in its `Authorization`
/// header, and the only thing standing between another local process and a
/// session's status.
pub fn token() -> String {
    format!("{:016x}{:016x}", bits(), bits())
}

/// A version-4 UUID, formatted as Claude Code's `--session-id` wants it.
///
/// We mint the id rather than discovering it (L4 D3), which is what lets the
/// hook URL carry our own agent id and deletes nebula's whole correlation
/// problem.
pub fn uuid() -> String {
    let (hi, lo) = (bits(), bits());
    let bytes = [hi.to_be_bytes(), lo.to_be_bytes()].concat();
    let mut hex = String::with_capacity(36);
    for (i, byte) in bytes.iter().enumerate() {
        // Version 4 in the high nibble of byte 6, variant 1 in byte 8.
        let byte = match i {
            6 => (byte & 0x0f) | 0x40,
            8 => (byte & 0x3f) | 0x80,
            _ => *byte,
        };
        if matches!(i, 4 | 6 | 8 | 10) {
            hex.push('-');
        }
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uuid_is_shaped_like_one() {
        let id = uuid();
        assert_eq!(id.len(), 36);
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(parts[2].starts_with('4'), "version 4: {id}");
        assert!(
            ['8', '9', 'a', 'b'].contains(&parts[3].chars().next().expect("a variant nibble")),
            "variant 1: {id}"
        );
        assert!(id.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
    }

    #[test]
    fn two_of_anything_are_different() {
        assert_ne!(uuid(), uuid());
        assert_ne!(token(), token());
        assert_eq!(token().len(), 32);
    }
}
