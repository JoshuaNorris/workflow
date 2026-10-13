//! The Layer 4 seam: what a harness contributes, and the built-in one.
//!
//! Layer 4 supplies **data** — strings, ranks, theme roles, glyph pairs. Layer 3
//! decides layout, resolves a [`Role`] to a colour, picks the unicode or ASCII
//! glyph by terminal capability, and truncates to fit.
//!
//! **Deliberately not in this seam:** no `Frame`, no `Rect`, no `Style`, no
//! `Span`. The moment a harness can draw, `view/tree.rs` grows a per-harness arm
//! and we are back to nebula's 8,000-line file. A harness also contributes no
//! keybindings — it contributes *named actions*, which the jump list offers by
//! name. Binding one to a key would need an `Action` that carries an id, and
//! nothing wants that yet.
//!
//! The ids here **are** the ones the wire carries — `wf_core::status`, taken by
//! name rather than spelled again — because two crates have to agree on them
//! and an agreement by coincidence is not one. The rank, label, colour and
//! glyph are this side's, because they are what drawing needs.
//!
//! **There is one implementation and there will be one implementation**, because
//! Josh answered "Claude Code only" for v1 (overview Q, L4 Q1). The seam is here
//! anyway, and that is a deliberate call rather than an oversight: Layer 4's
//! status machine lands next, and the cost of it reaching into `view/` once is
//! permanent. What proves the seam is `tests/seam.rs`, which contributes a
//! second vocabulary from outside the crate and asserts the whole UI follows
//! it — the only way to know the boundary holds while only one side of it is
//! real.

use wf_core::status;

use crate::theme::Role;

/// Stable identifier for a status. Layer 4 supplies these.
pub type StatusId = &'static str;

/// The two ways to draw one mark. Layer 3 picks, by terminal capability.
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub unicode: char,
    pub ascii: char,
}

#[derive(Clone, Copy, Debug)]
pub struct StatusKind {
    pub id: StatusId,
    /// For the row, the footer and the help screen.
    pub label: &'static str,
    /// Rollup severity — a parent shows the highest-ranked status beneath it.
    /// Layer 4 owns the ordering.
    pub rank: u8,
    pub role: Role,
    pub glyph: Glyph,
}

/// A short tag beside a session's name: "opus", "3 tools", "12m".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub text: String,
    pub role: Role,
}

impl Badge {
    pub fn new(text: impl Into<String>, role: Role) -> Badge {
        Badge {
            text: text.into(),
            role,
        }
    }
}

/// Something a harness can be asked to do, by name. Reached from the jump list;
/// carried out by Layer 4, which is the only side that knows what it means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HarnessAction {
    pub id: &'static str,
    pub label: &'static str,
}

/// What a harness is told about a session when asked to describe it.
///
/// A borrowed view rather than the node itself: the tree's shape is Layer 3's
/// business, and a harness that could walk it would start depending on it.
#[derive(Clone, Copy, Debug)]
pub struct SessionView<'a> {
    pub label: &'a str,
    pub status: Option<StatusId>,
    /// The freedoms it was launched with, spelled the way the CLI spells them
    /// — `acceptEdits`, and whatever else that CLI has. `None` when nobody
    /// said, which a harness answers with silence rather than a guess.
    pub permission_mode: Option<&'a str>,
    /// The model it is on, as the CLI names it (`claude-opus-5-5`, or `opus`
    /// before its first reply). `None` when nobody knows.
    pub model: Option<&'a str>,
}

pub trait Harness: Sync {
    /// Every status this harness can report, in any order. Ranks decide rollup.
    fn statuses(&self) -> &[StatusKind];

    /// Tags for a session's row. Empty is the normal answer.
    fn badges(&self, _session: &SessionView) -> Vec<Badge> {
        Vec::new()
    }

    /// A colour for the session's name, when the session is one worth picking
    /// out of the list at a glance. `None`, the normal answer, leaves the name
    /// the ordinary text colour.
    fn name_role(&self, _session: &SessionView) -> Option<Role> {
        None
    }

    /// A line for the pane's border when the harness has something to say that
    /// the screen alone does not — "starting…", "waiting for the model".
    fn pane_notice(&self, _session: &SessionView) -> Option<String> {
        None
    }

    /// A few words for the top corner of the pane's border, beside its title:
    /// what the session is running on.
    fn pane_label(&self, _session: &SessionView) -> Option<String> {
        None
    }

    /// Named commands, offered in the jump list alongside the sessions.
    fn actions(&self) -> &[HarnessAction] {
        &[]
    }

    /// An id the harness does not know renders as [`Harness::unknown`] rather
    /// than panicking — the table belongs to the other side of the seam and
    /// will gain entries without us.
    fn status(&self, id: &str) -> &StatusKind {
        self.statuses()
            .iter()
            .find(|k| k.id == id)
            .unwrap_or_else(|| self.unknown())
    }

    /// What a status nobody recognises looks like: the harness's least urgent
    /// one. Rank order is the harness's own, so its idlest state is the right
    /// answer here without Layer 3 having to know which that is.
    fn unknown(&self) -> &StatusKind {
        self.statuses()
            .iter()
            .min_by_key(|k| k.rank)
            .unwrap_or(&FALLBACK)
    }

    /// What every session looks like once the daemon has stopped answering.
    ///
    /// The one status Layer 3 asks for by meaning rather than by id, because it
    /// is the one Layer 3 decides: the last word from the daemon is not a
    /// status anyone should trust once there is no daemon. A harness that spells
    /// it `disconnected` gets this for free and any other spelling overrides
    /// it — without which, an unrecognised id would fall through to `unknown`
    /// and every offline session would read as idle.
    fn disconnected(&self) -> &StatusKind {
        self.status(DISCONNECTED)
    }

    fn rank(&self, id: &str) -> u8 {
        self.status(id).rank
    }
}

/// For a harness that declares no statuses at all. Never drawn in practice;
/// it exists so `status()` can return a reference rather than an `Option` that
/// every call site would have to spell out.
const FALLBACK: StatusKind = StatusKind {
    id: "unknown",
    label: "unknown",
    rank: 0,
    role: Role::Dim,
    glyph: Glyph {
        unicode: '·',
        ascii: '.',
    },
};

/// The one named action there is: ending a task and putting its checkout away.
/// Offered in the jump list rather than bound to a key, because it is the only
/// thing in the app that cannot be undone.
pub const RECLAIM: &str = "reclaim";

/// Start a finished session again, in a session of its own. What that means is
/// the other side's business: an agent carries on where it left off, anything
/// else runs the same program again. This side offers the verb and no more.
pub const START_AGAIN: &str = "start-again";

// **Taken from the wire's own vocabulary, not spelled again here.** These were
// literals that happened to match the daemon's, which is the kind of agreement
// that holds right up until it does not: a drift renders every session as the
// harness's idlest status, silently, and nothing anywhere would have said so.
pub const NEEDS_FEEDBACK: StatusId = status::NEEDS_FEEDBACK;
pub const STALLED: StatusId = status::STALLED;
pub const RUNNING: StatusId = status::RUNNING;
pub const FINISHED_UNREAD: StatusId = status::FINISHED_UNREAD;
pub const FINISHED: StatusId = status::FINISHED;
pub const FAILED: StatusId = status::FAILED;
pub const TERMINATED: StatusId = status::TERMINATED;
pub const DISCONNECTED: StatusId = status::DISCONNECTED;
pub const WAITING: StatusId = status::WAITING;
pub const FRESH: StatusId = status::FRESH;
pub const PAST: StatusId = status::PAST;
pub const ELSEWHERE: StatusId = status::ELSEWHERE;

/// Whether a session with this status has a process behind it to attach a pane
/// to. A conversation that is saved, or open in another window, is a row and
/// nothing else, and asking the daemon for its screen is asking for one that
/// does not exist.
pub fn has_a_screen(status: Option<StatusId>) -> bool {
    !matches!(status, Some(PAST | ELSEWHERE))
}

/// Claude Code, the only harness v1 has.
pub struct ClaudeCode;

/// Nebula's rank order, which answers "what most wants me?" rather than "what
/// changed most recently?", with one refinement: a finished session nobody has
/// looked at yet outranks one that has been read. The point of a done dot is
/// that it wants a human.
const CLAUDE_CODE_STATUSES: &[StatusKind] = &[
    StatusKind {
        // Above "needs you": a session that has been rate-limited or has run
        // out of credit is not waiting for an answer, it is stopped, and that
        // is worse news than a question.
        id: FAILED,
        label: "broken",
        rank: 6,
        role: Role::Err,
        glyph: Glyph {
            unicode: '×',
            ascii: '!',
        },
    },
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
        // Ranked with "needs you", because both mean the same thing for the
        // rollup: this row will not get anywhere without you, where a running
        // one will. It is a guess rather than a report, so it says so in
        // amber and in the word, not by hiding further down the order.
        id: STALLED,
        label: "gone quiet",
        rank: 5,
        role: Role::Warn,
        glyph: Glyph {
            unicode: '◎',
            ascii: '?',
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
        // Between "done" and "done, seen": it is the person's own mark, so it
        // is not news, but it is a session they said they are coming back to,
        // which is more than a finished one nobody cares about.
        id: WAITING,
        label: "waiting",
        rank: 2,
        role: Role::Wait,
        glyph: Glyph {
            unicode: '●',
            ascii: '~',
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
    // **Last, and rank 0 like `idle`**: an id nobody recognises is drawn as the
    // lowest rank, and `min_by_key` takes the first of a tie, so `idle` has to
    // stay ahead of these for that to still mean idle.
    StatusKind {
        // A conversation on disk with nothing running behind it. Enter picks it
        // up. Quiet on purpose: most of a project's list is this.
        id: PAST,
        label: "saved",
        rank: 0,
        role: Role::Dim,
        glyph: Glyph {
            unicode: '◦',
            ascii: 'o',
        },
    },
    StatusKind {
        // Open in another window. Listed so it is not forgotten, and not
        // offered: a second copy would write into the same transcript.
        id: ELSEWHERE,
        label: "open elsewhere",
        rank: 0,
        role: Role::Muted,
        glyph: Glyph {
            unicode: '◇',
            ascii: '~',
        },
    },
];

/// What each permission mode is called on a row: a word, because the row has
/// a rank, a name and a state on it already and this is the least of the four.
/// A mode nobody here knows is shown as the CLI spells it — still true, and
/// better than dropping the one thing that makes a launch different.
fn freedoms(mode: &str) -> Badge {
    match mode {
        "acceptEdits" => Badge::new("edits", Role::Dim),
        // What every launch is now, so it is the quiet one: a row that says
        // anything else is the row worth looking at.
        "auto" => Badge::new("auto", Role::Dim),
        // Loud on purpose: a session that was never going to ask is the one
        // worth noticing across a list of rows that all say `edits`.
        "bypassPermissions" => Badge::new("bypass", Role::Warn),
        "plan" => Badge::new("plan", Role::Dim),
        "default" => Badge::new("asks", Role::Dim),
        other => Badge::new(other.to_string(), Role::Dim),
    }
}

/// A model as a person would say it: `claude-opus-5-5` is `Opus 5.5`, and
/// `claude-3-5-haiku-20241022` is `Haiku 3.5`. The family, then the version,
/// with the date some ids carry left off — it says nothing the version does
/// not. An id with no family in it is shown as it came.
fn model_name(id: &str) -> String {
    let id = id.strip_prefix("claude-").unwrap_or(id);
    let mut family = None;
    let mut version = Vec::new();
    for part in id.split('-') {
        if part.chars().all(|c| c.is_ascii_digit()) {
            if part.len() <= 2 {
                version.push(part);
            }
        } else if family.is_none() {
            family = Some(part);
        }
    }
    let Some(family) = family else {
        return id.to_string();
    };
    let mut chars = family.chars();
    let mut name: String = chars
        .next()
        .map(|c| c.to_ascii_uppercase())
        .into_iter()
        .collect();
    name.push_str(chars.as_str());
    if !version.is_empty() {
        name.push(' ');
        name.push_str(&version.join("."));
    }
    name
}

/// What every launch asks for, and so what a row needs no tag to say.
const USUAL_MODEL: &str = "Opus";

/// The model whose sessions are coloured in the list, name and all, rather
/// than only tagged: the tag is at the end of the row, where a scan down the
/// names never looks.
const SPOTTED_MODEL: &str = "Fable";

fn spotted(id: &str) -> bool {
    model_name(id).split(' ').next() == Some(SPOTTED_MODEL)
}

/// The tag for a session on any other model: its family alone, because the
/// row is short of room and the version is on the pane's border.
fn unusual_model(id: &str) -> Option<Badge> {
    let name = model_name(id);
    let family = name.split(' ').next().unwrap_or(&name);
    (family != USUAL_MODEL).then(|| Badge::new(family.to_lowercase(), Role::Muted))
}

const CLAUDE_CODE_ACTIONS: &[HarnessAction] = &[
    HarnessAction {
        id: START_AGAIN,
        label: "start this session again",
    },
    HarnessAction {
        id: RECLAIM,
        label: "put this task's checkout away",
    },
];

impl Harness for ClaudeCode {
    fn statuses(&self) -> &[StatusKind] {
        CLAUDE_CODE_STATUSES
    }

    /// The model, when it is not Opus, and the freedoms the session was
    /// launched with (T13).
    ///
    /// Every launch asks for Opus, so a model tag only appears on a row that
    /// is on something else — a `/model` partway through, or a conversation
    /// started outside the app — and the odd one out stands out. It comes
    /// first because badges are dropped from the end when a row is short of
    /// room, and it is the more surprising of the two.
    ///
    /// The freedoms say the same thing on every row today, because nothing in
    /// the app can choose a mode yet. They are here anyway for the one case
    /// where they would *not* agree: two launch paths spelling the freedoms
    /// separately is a real bug this project has already had, and a row that
    /// says which it got makes the next one visible to the eye rather than
    /// only to a test.
    fn badges(&self, session: &SessionView) -> Vec<Badge> {
        session
            .model
            .and_then(unusual_model)
            .into_iter()
            .chain(session.permission_mode.map(freedoms))
            .collect()
    }

    /// Fable's sessions, so they can be found by eye in a long list.
    fn name_role(&self, session: &SessionView) -> Option<Role> {
        session.model.filter(|id| spotted(id)).map(|_| Role::Model)
    }

    /// The model, version and all: `Opus 5.5`.
    fn pane_label(&self, session: &SessionView) -> Option<String> {
        session.model.map(model_name)
    }

    fn actions(&self) -> &[HarnessAction] {
        CLAUDE_CODE_ACTIONS
    }
}

static CLAUDE_CODE: ClaudeCode = ClaudeCode;

/// The harness the app runs with until Layer 4 supplies its own.
///
/// `&'static` rather than a `Box`: every harness there will ever be is known at
/// startup, and a shared reference is what lets the tree hold one without the
/// rollup having to borrow the model back.
pub const BUILTIN: &dyn Harness = &CLAUDE_CODE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_is_named_the_way_a_person_says_it() {
        assert_eq!(model_name("claude-opus-5-5"), "Opus 5.5");
        assert_eq!(model_name("claude-sonnet-4-5-20250929"), "Sonnet 4.5");
        assert_eq!(model_name("claude-3-5-haiku-20241022"), "Haiku 3.5");
        assert_eq!(model_name("claude-opus-4-20250514"), "Opus 4");
        assert_eq!(model_name("opus"), "Opus");
    }

    #[test]
    fn opus_carries_no_tag_and_anything_else_does() {
        assert_eq!(unusual_model("claude-opus-5-5"), None);
        assert_eq!(unusual_model("opus"), None);
        assert_eq!(
            unusual_model("claude-fable-5-1"),
            Some(Badge::new("fable", Role::Muted))
        );
    }

    #[test]
    fn only_a_fable_session_has_its_name_coloured() {
        let on = |model| SessionView {
            label: "s",
            status: None,
            permission_mode: None,
            model,
        };
        let cc = ClaudeCode;
        assert_eq!(
            cc.name_role(&on(Some("claude-fable-5-1"))),
            Some(Role::Model)
        );
        assert_eq!(cc.name_role(&on(Some("fable"))), Some(Role::Model));
        assert_eq!(cc.name_role(&on(Some("claude-opus-5-5"))), None);
        assert_eq!(cc.name_role(&on(Some("claude-sonnet-5-5"))), None);
        assert_eq!(cc.name_role(&on(None)), None);
    }
}
