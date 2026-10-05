//! **The table.** Every load-bearing fact this app believes about Claude
//! Code, each against the build it was read off.
//!
//! Nothing but data, so a person who arrives from a line in `daemon.log`
//! reads findings rather than machinery. The argument — why this exists, why
//! a mismatch is never a refusal, how the version is got for almost nothing —
//! is in [`super`].
//!
//! Adding a row: say what was found, **what a person sees when it is no
//! longer true**, and how to look again without guessing. A row that cannot
//! answer the middle one is not worth keeping, and the suite says so.

/// One fact about the CLI, read off one build of it.
#[derive(Clone, Copy, Debug)]
pub struct Finding {
    /// The ticket or decision it came out of, so the plan can be read beside
    /// it.
    pub ticket: &'static str,
    /// The build it was read off, or `unknown` where the record does not say.
    pub read_off: &'static str,
    /// The day somebody looked.
    pub looked: &'static str,
    /// What was found.
    pub what: &'static str,
    /// Where in this tree the fact is spent. Paths from the repository root; a
    /// test fails if one of them stops existing, so a rename cannot orphan a
    /// row.
    pub lives_in: &'static [&'static str],
    /// **What a person sees when this has stopped being true.** The reason the
    /// table is worth keeping: a symptom is what somebody arrives with.
    pub symptom: &'static str,
    /// How to look again without guessing.
    pub recheck: &'static str,
}

/// Said where a version would go when nobody wrote one down.
pub const UNKNOWN: &str = "unknown";

/// **The table.** Everything load-bearing this app believes about Claude Code.
pub const FINDINGS: &[Finding] = &[
    Finding {
        ticket: "T11",
        read_off: "2.1.281",
        looked: "2026-09-24",
        what: "The CLI emits no `OSC 9;4` progress sequence of any kind. Not in a \
               recorded two-turn session under our own pseudoconsole, and not in the \
               binary either, so it is an absence rather than a terminal it declined \
               to tell.",
        lives_in: &["crates/wf-screen/src/progress.rs"],
        symptom: "None, today — the scanner is correct and simply never fires. If this \
                  changes the app gets *better*: a cancelled turn would be reported \
                  rather than guessed at, and the silence rule below would stop being \
                  the only answer.",
        recheck: "Search the CLI binary for `]9;4`, or record a session and search the \
                  log. `crates/wf-screen/tests/fixtures/claude-code.120x30.recipe` has \
                  the recorder's command line.",
    },
    Finding {
        ticket: "T18",
        read_off: "2.1.281",
        looked: "2026-09-24",
        what: "No hook fires when a person presses Esc to cancel a turn. Checked at the \
               same time as T11, and it is the other half of the same silence: a \
               cancelled turn reports nothing at all.",
        lives_in: &["crates/wf-agent/src/status.rs"],
        symptom: "A row cancelled by hand would sit yellow for ever. It does not, \
                  because the daemon calls a working session whose screen has shown \
                  nothing for a minute `stalled` — a guess, worded as one. If the CLI \
                  ever does report a cancel, that guess should be retired rather than \
                  kept beside it.",
        recheck: "Run a turn under `WORKFLOW_HOOK_LOG`, press Esc, and read the file. \
                  Nothing arriving is the finding.",
    },
    Finding {
        ticket: "T20",
        read_off: "2.1.282",
        looked: "2026-09-24",
        what: "The hook events this app asks for exist and are spelled this way — \
               including `PermissionDenied`, `Elicitation` and `ElicitationResult`, \
               which the plan never asked for and which are the answered side of a \
               question.",
        lives_in: &["crates/wf-agent/src/hooks/mod.rs"],
        symptom: "A renamed or withdrawn event is the silent one: the settings file \
                  still asks for it, the CLI never sends it, and the row simply never \
                  moves. A refused permission leaves a red dot red; a withdrawn `Stop` \
                  leaves a finished agent yellow.",
        recheck: "Search the CLI binary for `hook_event_name:x(\"` and compare the list \
                  against `hooks::EVENTS`. It is a grep, not a run.",
    },
    Finding {
        ticket: "T20",
        read_off: "2.1.282",
        looked: "2026-09-24",
        what: "The ten `notification_type`s a `Notification` can carry, and which four \
               of them mean a person is being waited on. `worker_permission_prompt` — \
               a subagent asking — had been missed entirely, and matching the bare word \
               `permission` would have reddened a row for something being granted.",
        lives_in: &["crates/wf-agent/src/hooks/mod.rs"],
        symptom: "A new type nobody has placed: the red dot misses a question, or \
                  lights for something that is not one. This is the one failure the \
                  code can see for itself — an unplaced type is said in the log by \
                  `surprised_by`, once per distinct value.",
        recheck: "Search the CLI binary for `notificationType:\"` and compare against \
                  `ASKS` and `DOES_NOT_ASK` together.",
    },
    Finding {
        ticket: "T3",
        read_off: "2.1.282",
        looked: "2026-09-24",
        what: "Where the CLI keeps the trust flag and how it spells it: \
               `<CLAUDE_CONFIG_DIR>/.claude.json` — one per account signed in, not one \
               file — under `projects[<path>].hasTrustDialogAccepted`, with the path \
               forward-slashed even on Windows. Trust reaches a worktree from the \
               repository it was cut from.",
        lives_in: &["crates/wf-agent/src/trust.rs"],
        symptom: "A new task opens on *\"Is this a project you created or one you \
                  trust?\"* and stops there, having had somebody's config file edited \
                  for nothing. The row says the agent started; the agent has done \
                  nothing. Every way of being wrong here fails silently and identically.",
        recheck: "Mark a throwaway worktree by hand, start the CLI in it under a \
                  pseudoconsole, and see whether it asks. Three runs, no tokens — the \
                  CLI never gets as far as a turn.",
    },
    Finding {
        ticket: "T3",
        read_off: "2.1.282",
        looked: "2026-09-24",
        what: "`bypassPermissions` is refused until a person accepts a full-screen \
               disclaimer once per account, and nothing in this app can answer one. \
               That is why `LAUNCH_MODE` is not that one (it was `acceptEdits`, and \
               is `auto` since 2026-10-05 — which a session launched by this app has \
               been seen running in, with no dialog).",
        lives_in: &["crates/wf-agent/src/harness.rs"],
        symptom: "Every launch stops dead on a modal the app cannot see, on both the \
                  start and the resume path. Watched by hand twice.",
        recheck: "Launch with `--permission-mode bypassPermissions` on an account that \
                  has never accepted it.",
    },
    Finding {
        ticket: "L4 D1",
        read_off: UNKNOWN,
        looked: "2026-09-23, during the hook spike",
        what: "Hooks may be `\"type\": \"http\"`, POSTing the payload to a URL with \
               headers of our choosing. That one fact deletes the whole script-on-disk \
               hook layer: no shell, no `curl`, no Windows quoting.",
        lives_in: &[
            "crates/wf-agent/src/hooks/mod.rs",
            "crates/wf-agent/src/hooks/listen.rs",
        ],
        symptom: "No hook ever arrives and every row is a grey process dot. Loud, at \
                  least: it fails for every session at once rather than for one.",
        recheck: "Launch with a settings file and watch the listener, or read the hook \
                  schema out of the binary.",
    },
    Finding {
        ticket: "L4 D1",
        read_off: UNKNOWN,
        looked: "2026-09-23, during the hook spike",
        what: "Hooks given with `--settings` **merge** with the user's own rather than \
               replacing them, and `SessionStart` is the one event HTTP hooks are \
               refused for.",
        lives_in: &["crates/wf-agent/src/hooks/mod.rs"],
        symptom: "If merging stopped, the person's own hooks would stop running under \
                  this app and nobody would connect the two. If `SessionStart` became \
                  available it would change nothing — we mint the session id ourselves \
                  and never needed it.",
        recheck: "Launch with a settings file beside a user hook that leaves a trace, \
                  and check both ran.",
    },
    Finding {
        ticket: "L4 D1",
        read_off: UNKNOWN,
        looked: "2026-09-23, during the hook spike",
        what: "`background_tasks` is **empty on `Stop`**, whatever is really running, \
               and a true list on `SubagentStop` taken before the one stopping is \
               removed.",
        lives_in: &[
            "crates/wf-agent/src/hooks/mod.rs",
            "crates/wf-agent/src/status.rs",
        ],
        symptom: "The green dot is what this costs. If `Stop` started carrying a real \
                  list, the turn could be gated on the payload instead of on our own \
                  count; if `SubagentStop` stopped carrying one, a dropped start or \
                  stop would hold a row yellow for ever instead of healing on the next \
                  one.",
        recheck: "Run a turn that starts subagents under `WORKFLOW_HOOK_LOG` and read \
                  the two payloads.",
    },
    Finding {
        ticket: "L4 D5",
        read_off: UNKNOWN,
        looked: "2026-09-23",
        what: "The launch flags: `--session-id`, `--settings`, `--name`, `--model`, \
               `--effort`, `--permission-mode`, `--resume`, and `--` before a \
               positional prompt so a prompt beginning with a dash stays a prompt.",
        lives_in: &["crates/wf-agent/src/harness.rs"],
        symptom: "The only loud one in this table. A withdrawn flag makes the CLI exit \
                  with its own complaint, in the pane, where somebody will read it. \
                  Worth a row anyway, because it is the fact the whole layer rests on.",
        recheck: "`claude --help`.",
    },
    Finding {
        ticket: "M4",
        read_off: UNKNOWN,
        looked: "2026-09-23, and it cost a live run to find",
        what: "The Windows install layout. `claude` on PATH is three files: an \
               extensionless shell script `CreateProcess` cannot run, a `claude.cmd` \
               npm shim that `cmd.exe` mangles the quoting of, and the real \
               `node_modules/@anthropic-ai/claude-code/bin/claude.exe` the shim names.",
        lives_in: &[
            "crates/wf-agent/src/harness.rs",
            "crates/wf-agent/src/known/findings.rs",
        ],
        symptom: "A session dies instantly with `'C:\\Program' is not recognized as an \
                  internal or external command`. It is also the fact *this file* rests \
                  on: the version is read out of the `package.json` beside that \
                  program, so a layout change makes the version unknown rather than \
                  wrong.",
        recheck: "`where claude` on Windows, then read the `.cmd` and look at what it \
                  names.",
    },
];
