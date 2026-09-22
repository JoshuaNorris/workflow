//! The status vocabulary — held here as *data*, owned by Layer 4.
//!
//! This is the `StatusKind` half of the Layer 4 seam, seeded with Claude Code's
//! states so the tree has something to roll up before Layer 4 exists. When the
//! harness trait lands (M3.9) this table moves behind `Harness::statuses()` and
//! nothing else in Layer 3 changes, because nothing else in Layer 3 knows what
//! any of these mean.
//!
//! Layer 3 owns exactly three things about a status: that it has a `rank` to
//! roll up by, a `Role` to resolve to a colour, and a glyph pair to pick from.

use crate::theme::Role;

/// Stable identifier for a status. Layer 4 supplies these.
pub type StatusId = &'static str;

#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub unicode: char,
    pub ascii: char,
}

#[derive(Clone, Copy, Debug)]
pub struct StatusKind {
    pub id: StatusId,
    /// For the row and the help screen.
    pub label: &'static str,
    /// Rollup severity — a parent shows the highest-ranked status beneath it.
    pub rank: u8,
    pub role: Role,
    pub glyph: Glyph,
}

pub const NEEDS_FEEDBACK: StatusId = "needs_feedback";
pub const RUNNING: StatusId = "running";
pub const FINISHED_UNREAD: StatusId = "finished_unread";
pub const FINISHED: StatusId = "finished";
pub const TERMINATED: StatusId = "terminated";
pub const DISCONNECTED: StatusId = "disconnected";
pub const FRESH: StatusId = "fresh";

/// Nebula's rank order, which answers "what most wants me?" rather than "what
/// changed most recently?", with one refinement: a finished session nobody has
/// looked at yet outranks one that has been read. The point of a done dot is
/// that it wants a human.
const TABLE: &[StatusKind] = &[
    StatusKind {
        id: NEEDS_FEEDBACK,
        label: "needs you",
        rank: 5,
        role: Role::Err,
        glyph: Glyph {
            unicode: '●',
            ascii: '!',
        },
    },
    StatusKind {
        id: RUNNING,
        label: "running",
        rank: 4,
        role: Role::Accent,
        glyph: Glyph {
            unicode: '◐',
            ascii: '>',
        },
    },
    StatusKind {
        id: FINISHED_UNREAD,
        label: "done",
        rank: 3,
        role: Role::Done,
        glyph: Glyph {
            unicode: '●',
            ascii: '+',
        },
    },
    StatusKind {
        id: FINISHED,
        label: "done, seen",
        rank: 2,
        role: Role::Muted,
        glyph: Glyph {
            unicode: '○',
            ascii: 'o',
        },
    },
    StatusKind {
        id: DISCONNECTED,
        label: "disconnected",
        rank: 1,
        role: Role::Warn,
        glyph: Glyph {
            unicode: '◌',
            ascii: '-',
        },
    },
    StatusKind {
        id: TERMINATED,
        label: "stopped",
        rank: 1,
        role: Role::Dim,
        glyph: Glyph {
            unicode: '×',
            ascii: 'x',
        },
    },
    StatusKind {
        id: FRESH,
        label: "idle",
        rank: 0,
        role: Role::Dim,
        glyph: Glyph {
            unicode: '·',
            ascii: '.',
        },
    },
];

pub fn all() -> &'static [StatusKind] {
    TABLE
}

/// An id Layer 3 does not recognise renders as idle rather than panicking — the
/// table belongs to Layer 4 and will gain entries without us.
pub fn kind(id: StatusId) -> &'static StatusKind {
    TABLE
        .iter()
        .find(|k| k.id == id)
        .unwrap_or(&TABLE[TABLE.len() - 1])
}

pub fn rank(id: StatusId) -> u8 {
    kind(id).rank
}
