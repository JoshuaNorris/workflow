# Layer 4 — Agent Integration

## What this layer is responsible for

Turning a terminal pane into a *supervised coding agent*: knowing how to launch and resume a
harness CLI, knowing what that agent is doing right now (the status dot), cutting and reclaiming
the git worktree it works in, and pushing a prompt into a live session. Everything above the
bytes — Layers 1–3 move bytes, draw them, and store them; this layer gives them meaning.

Findings below marked **[verified]** were tested live against Claude Code 2.1.278 on this Windows 11
machine on 2026-09-21. Findings marked **[docs]** come from code.claude.com and were not re-tested.

---

## Key decisions

### D1 — Status detection: hooks over HTTP, primary; no screen-scraping

**Options**

| | mechanism | verdict |
|---|---|---|
| (a) scrape the emulated screen | regex the vt grid for "esc to interrupt", prompt boxes, spinner frames | **reject as primary** |
| (b) hooks → shell script → daemon | nebula's approach: `curl` one-liner in `settings.local.json` | reject |
| (c) hooks → **HTTP hook type** → daemon | Claude Code POSTs the hook payload straight to our loopback port | **recommend** |

**Recommendation: (c), with two narrow non-scraping fallbacks.**

Claude Code supports a `"type": "http"` hook that POSTs the hook JSON directly to a URL, with
custom headers. **[verified]** — a local listener received live POSTs for `UserPromptSubmit`,
`PreToolUse`, `PostToolUse`, `Stop` and `SessionEnd`, each carrying the full payload body and our
`Authorization: Bearer` header:

```
REQ /h?event=Stop AUTH=Bearer TESTTOKEN
BODY={"session_id":"252c4a41-…","transcript_path":"C:\\Users\\Josh\\.claude-accounts\\…jsonl",
      "cwd":"C:\\Users\\Josh\\Desktop\\Workflow","prompt_id":"eccb54b2-…",
      "permission_mode":"acceptEdits","effort":{"level":"high"},"hook_event_name":"Stop",
      "stop_hook_active":false,"last_assistant_message":"ok","background_tasks":[],"session_crons":[]}
```

This is the single most important finding in this layer. It deletes, at a stroke, everything that
makes nebula's hook layer painful: **no hook script on disk, no shell, no `curl` dependency, no
Windows quoting, no `.ps1`/`.sh` fork, no env-var guard, no "is this hook from a foreign session"
problem** (each session gets its own URL with its own token and agent id). Nebula's
`hooks/installer.rs` is 1,024 lines; ours should be under 100.

One confirmed limitation: **`SessionStart` does not support HTTP hooks** **[verified]** —
`Skipping HTTP hook … — HTTP hooks are not supported for SessionStart`. Every other event we
configured registered without complaint. We do not need `SessionStart` (see D3), so this costs us
nothing today. If a future event we need is command-only, that one event falls back to exec-form
(see D4).

**Fallbacks, both structured, neither a regex over the screen:**

1. **PTY exit** (from Layer 1): process died → `Gone`, nonzero while working → `Failed`.
2. **OSC 9;4 progress** (from Layer 1): Claude Code emits terminal progress state. This is the
   *only* signal that survives a user pressing Esc to cancel a turn — no hook fires there at all
   (nebula learned this the hard way; see its `status.rs` header). I am asking Layer 1 to parse
   OSC 9;4 into a typed `Progress { busy: bool }` event. That is a 20-line parser, not scraping.

   > **This premise is false, found 2026-09-24 (T11).** Claude Code v2.1.281 emits no `OSC 9` at
   > all, and the sequence is not in its binary. The parser was built and is correct; the signal
   > it parses never arrives, so the second fallback does not exist and a cancelled turn has no
   > structured signal of any kind. See the M4.5 write-up below, and **T18**.

**Cost of being wrong:** low and recoverable. If HTTP hooks are removed or regress, the same
payloads are available via exec-form command hooks pointed at a tiny `workflow-hook` binary we
already ship — same daemon endpoint, same JSON, ~1 day of work to switch. The status *machine*
does not change. That is why the transport is a seam and not a design.

**Why not scraping:** it is version-brittle (Claude Code's UI changes every few weeks), it forces
Layer 4 to depend on Layer 1's grid contents rather than on events, it cannot tell "waiting for a
permission answer" from "showing the last permission answer", and it would have to be re-learned
per harness. Nebula, which had every reason to scrape, chose hooks for everything and used the
screen only for OSC 9;4. Follow them there.

### D2 — Status model: five states, and honesty about the hard one

```
Fresh  →  Working  →  Done
              ↓  ↑
           Waiting          (+ Failed, Gone as terminal-ish states)
```

| event | transition |
|---|---|
| `UserPromptSubmit` | → Working |
| `PermissionRequest` | → Waiting |
| `PreToolUse` matcher `AskUserQuestion` | → Waiting |
| `Notification` type `permission_prompt` / `idle_prompt` / `agent_needs_input` | → Waiting (see caveat) |
| `PostToolUse` | → Working (an approval fires *no* hook of its own; the gated tool simply runs, and its `PostToolUse` is the first word that the user said yes) |
| `Stop` | → Done |
| `StopFailure` **[docs]** | → Failed, with the API error kind (rate_limit, overloaded, billing_error, …) |
| ~~`SessionEnd`~~ | not asked for since 2026-12-09: from Claude Code 2.1.341 a `--resume` continues under a new session id and ends the old one, so it marked every relaunched (moved) session dead at launch while it kept working. Only the PTY exiting means Gone. |
| PTY exit / `Progress{busy:false}` | → Gone / Done |

`StopFailure` is new relative to what nebula models and gives us a genuinely distinct *red-for-broken*
dot — "your agent is rate-limited" rather than "your agent is waiting for you". Worth having early.

**The hard part, stated plainly.** `Stop` fires when the *foreground* turn ends, but Claude runs
Task-tool subagents in the background — so a naive `Stop → green` shows "done" while five subagents
are still working. Nebula's answer is ~400 lines of subagent bookkeeping (track `agent_id` sets,
hold the Stop, drain grace, a 30-minute quiet grace, heal a finish back to running when a
`SubagentStart` races the Stop). It is the single most complicated thing in their codebase and it
is *load-bearing* — a wrong green dot is exactly the bug this whole product exists to prevent.

**Recommendation:** ship M4.2 with plain `Stop → Done`, then spike this before hardening: the Stop
payload we captured carries `"background_tasks":[]` and `"session_crons":[]` **[verified]**. If
`background_tasks` enumerates live subagents, we can gate the Stop on its own payload in ten lines
and skip nebula's entire subagent-set machine. I have not confirmed what populates that field —
**this is the highest-value unknown in the layer** and should be a half-day experiment (run a
session that spawns a subagent, capture the Stop payload) before writing any gating code.

> **Answered 2026-09-23, and it changed the plan. `background_tasks` is empty on `Stop`** — one
> arrived with an empty list and a last message saying two subagents were still running, so the
> cheap gate does not exist and `Stop → Done` was never shipped naive. **`SubagentStart` and
> `SubagentStop` are hooks in their own right, each carrying an `agent_id`**, so the gate is a set
> of live ids: insert on start, remove on stop, and a `Stop` arriving while the set is non-empty is
> held rather than believed. Nebula needs ~400 lines here because it reconstructs that set from one
> side; we are handed both. The run is in `spikes/subagent-probe`.
>
> **Corrected after review:** the field is *not* useless — on `SubagentStop` it carries the whole
> list, ids and all, taken before the one stopping is removed. The machine prefers that list to its
> own tally whenever one arrives, so a `SubagentStart` we never saw heals on the next stop instead
> of holding a row yellow until the quiet timeout. The first write-up of this said "always empty",
> which the captured log beside it refutes.

The `Notification` caveat is also real and worth writing down now: Claude sends
`permission_prompt` from a **timer**, only once a dialog has sat untouched, so one can land
*after* the user already answered and would pin a row red for the rest of the turn. Nebula guards
this with a short grace after leaving `Waiting`. Budget for a grace window; don't discover it in
production.

### D3 — We mint the session id

`claude --session-id <uuid>` accepts a UUID we generate **[verified]**. Take it.

Nebula cannot do this, so it has to *discover* the session id from hook payloads, and then carries
a whole sub-problem: an id saved at `SessionStart` for a CLI nobody typed into resumes into "No
conversation found", so the id may only be persisted after a turn has actually run. All of that
disappears if the id is ours from before the process starts. It also means our per-session hook URL
can carry our own agent id and we never have to correlate.

Consequence: `SessionStart` (the one event HTTP hooks don't support) is not needed.

### D4 — Hook delivery: per-session `--settings`, never the user's files

`claude --settings <file-or-json>` loads additional settings, and **hooks from `--settings` merge
with the user's hooks rather than replacing them** **[verified]** — in the same test run, our
`--settings` Stop hook fired *and* Josh's own `SessionEnd` hook from `~/.claude/settings.json`
(`archive-flush.ps1`) ran to completion.

So: write one small JSON file per session into our own state dir, pass it with `--settings`, and
**never touch `~/.claude/settings.json`, `.claude/settings.json`, or `.claude/settings.local.json`.**

This matters concretely: Josh already has real hooks in his user settings (`Stop` and
`Notification` → `notify.ps1`, `SessionEnd` → `archive-flush.ps1`) **[verified]**. Nebula's design
would merge into his project settings, tag its groups `_nebulaManaged`, and strip-and-rebuild them
on every spawn — an entire clobber-avoidance protocol, plus an uninstall story, plus a "what if the
file is corrupt" abort path. We need none of it. Nothing we write is ever in a file he owns, and
there is nothing to clean up if the daemon dies.

Prefer a temp **file** over an inline JSON string: a large JSON blob on a Windows command line is a
quoting hazard for no benefit.

Note the footgun: `--bare` and `--safe-mode` **skip hooks entirely** **[verified in `--help`]**.
If a harness definition ever grows a "extra args" field, those two flags silently blind the dot.
Refuse them, or warn.

### D5 — Harness pluggability: data-driven from day one, but only one dialect

**Options:** hardcoded enum · config-file-driven · both.

**Recommendation: both, nebula's shape, minus the ceremony.** A compiled-in table of built-in
`HarnessDef`s, overridable and extendable by a `harnesses` map in our config file, merged at
startup. Adding or repointing a CLI is a config edit, not a recompile.

Nebula's `harness.rs` is the best-designed file in their tree and its central claim is right: make
every launch behavior *data* (`--model` flag, resume flag vs. resume subcommand, skip-permissions
flag, system-prompt flag) so a new CLI needs no new match arm. Copy the idea, not the surface: they
carry `ModelSpec`/`EffortSpec`/`ResumeSpec`/`SystemSpec` plus three bespoke escape hatches
(Cursor's composed `model-effort` id, Codex's `-c key=value` pairs, `--cloud=`). We should ship the
four flags Claude Code needs and add fields only when a second harness actually forces one.

**Be honest about the limit:** launching is pluggable; *status* is not. Status depends on a hook
dialect, and a hook dialect is per-CLI engineering. A harness defined purely in config and with no
`status` block gets process-level status only (Fresh / Working-on-launch / Gone) — a grey-ish dot,
not the signature one. Nebula says exactly this (`hooks: Option<String>` naming a built-in
dialect; without one "they stay process-based"). Put that in the config file's docs so nobody
expects a config edit to buy them a green dot.

**Cost of being wrong:** if Josh only ever uses Claude Code (see Q1), the data-driven table is ~150
lines of over-engineering that costs nothing and can be collapsed later. If we hardcode and he adds
Codex, it's a refactor through every call site. Asymmetric — build the table.

### D6 — Worktrees: we own them

`claude -w/--worktree` exists **[verified in `--help`]**, and so does `WorktreeCreate`/`WorktreeRemove`
hooks **[docs]**. Don't use them. We need the worktree to exist *before* the agent launches (it's
the cwd, and it's the row in the UI), we need it to outlive any single session, and we need
deterministic paths. Drive `git worktree` ourselves.

**Layout:** `<repo>/../<repo-name>-worktrees/<branch-with-slashes-as-dashes>` — nebula's choice,
and correct: siblings, not nested (a nested worktree pollutes the parent's status and its ignore
rules), and predictable enough that a human can find it.

**Base branch:** cut from the fetched `origin/HEAD` with `--no-track`, not from the root checkout's
HEAD. Root checkouts are routinely behind or on some other branch, and a branch tracking
`origin/main` aims its first `git push` at main.

### D7 — Sending input: dumb first, queue later

Layer 1 owns "write these bytes to the PTY". Layer 4 owns *what* to write: take a prompt string,
sanitize it (strip control sequences — a pasted escape must not reach the CLI as a keystroke), send
it as a bracketed paste, then send Enter as a separate write after a short delay. Every agent TUI
gets confused by a paste ending in `\r` that it treats as submit-mid-paste.

**Do not build a prompt queue in M4.** The "next turn box" — type while the agent works, auto-submit
when it finishes — is a genuinely nice feature that depends on trusting the Done transition. Build
it *after* the status machine is trustworthy, or it will submit into a busy session and look broken.
The status machine already gives it to us for free once it's solid: on `Stop`, if a queued prompt
exists, send it.

The launch-time case is separate and easy: Claude Code takes a positional prompt, so the first
prompt is just an argv element.

---

## Milestones

**M4.0–M4.5 — the whole layer, built as one.** ✔ **DONE 2026-09-23** *(depends: the daemon M3.5
pulled forward, and M3.7's harness seam)*

Six entries, built together on Josh's call. They are one change seen from six sides: a launch
nobody can watch is not worth having, a status machine with nothing to launch cannot be tested, and
the two halves of "put a task away" — cutting the worktree and reclaiming it — are the same
knowledge about who owns a checkout. Splitting them would have meant three passes over the same
three files and a status machine written against a launch that did not exist yet.

| Plan | Built |
|---|---|
| M4.0 Harness definition + launch | As written, and then twice as far: finding `claude` on Windows needed following the npm shim, not only `PATHEXT` |
| M4.1 Session identity + the hook channel | As written |
| M4.2 The status machine | As written, **minus "naive `Stop → Done`"** — the spike came first, so the subagent gate was built with the machine rather than bolted on after it |
| M4.3 Worktree lifecycle | As written, plus the ownership flag the overview asked for, and adoption at startup |
| M4.4 Send a prompt to a live session | As written |
| M4.5 Status hardening | All four parts: subagent gating, the late-notice grace, cancel detection via OSC 9;4, and resume |
| M4.6 Harness config file | Cut, as the overview said. The table is still data; there is one row in it |

**Works, as built:** `n` on a project asks for a branch and a first instruction, cuts a worktree
beside the repository, launches Claude Code in it and puts the cursor on the new row. Leave the
branch blank and it works in the project's own directory instead, and nothing there is ever ours to
clean up. The row goes yellow while the agent works, red when it wants you, green when it finishes,
grey when it stops, and a colour of its own when the model errors the turn out. `p` sends a follow
-up to the selected session without taking its pane. The jump list offers "put this worktree away",
which asks first, ends what is running in it, and refuses outright for a checkout we did not cut;
and "pick this session up again", which carries on the same conversation in a session of its own.
`cargo test` is 351 tests across the workspace, 98 of them new — the suite was 253 at M3.7 — and
one more that is ignored by default because it spends money. Anything the daemon refuses says so in
a panel rather than going quiet, which it did not until a review asked what happens when a branch
will not cut.

**The spike, first, and what it changed.** The overview asked for half a day on one unknown before
M4.2 was written, and it was worth every minute — `spikes/subagent-probe` has the run. Two answers:

- **`background_tasks` is empty on `Stop`** — carrying an empty list while its own last message
  said two subagents were still running. The ten-line gate the plan hoped for does not exist, and a
  naive `Stop → green` would have lied on the first real turn. (It is *not* empty everywhere: see
  the third finding.)
- **`SubagentStart` and `SubagentStop` are hooks in their own right, and both carry an `agent_id`.**
  So the gate is a set of live ids — about twenty lines, and better evidence than the payload would
  have been. Nebula spends ~400 lines here because it is reconstructing that set from one side of
  it; we are handed both.

- **On `SubagentStop`, `background_tasks` is a full list** — every subagent still live, ids and
  all, snapshotted before the one stopping is taken out. Found on the second reading of the same
  log, after a review called out the overreach in the sentence above. The machine now prefers that
  list to its own tally, which is what makes a dropped hook heal on the next one rather than hold a
  row yellow for half an hour.

A fourth finding changed a smaller decision: **a subagent finishing comes back as a
`UserPromptSubmit` nobody typed**, carrying a `<task-notification>` body. Treating a prompt as "the
session is working again" stays right. Naming a row from a prompt is only right for the *first*
one, or rows start calling themselves `<task-notification>`.

**Decisions made while building:**

- **The hook transport contradiction is resolved in favour of the tested one.** *(The HTTP path is
  demonstrated by `spikes/subagent-probe/captured.log` and by the daemon's own tests; the claim
  that `--settings` hooks merge with the user's own, and that `SessionStart` refuses HTTP hooks,
  come from the 2026-09-21 session that wrote this plan and have no artifact in the repo.)* The overview
  settled HTTP hooks (L4 D1) and also carried L2 D6, which says hooks shell out to our own CLI over
  the existing pipe and there is no second listener. Both cannot be true. The HTTP path was
  verified live twice, costs a ~150-line listener with no process spawn per event, and deletes the
  shell question entirely; D6's cost — a process spawn per hook, several per turn — is the one
  number that file said it would measure rather than assume. HTTP wins; D6 stands as the fallback
  it describes.
- **An agent's id is its row's id.** The hook URL carries the session row's own number, so a report
  needs no correlating and no session-id discovery. That is what minting the id ourselves buys, and
  it is why the row has to exist before the argv does — hence `start_session_with`, which takes a
  closure that spells the launch once the id is known.
- **The status ids moved to `wf-core`.** Three crates have to agree on the spelling of "running";
  all three had it as a literal. What a status *means* — its rank, colour, glyph and label — is
  still the harness's table in Layer 3, and the daemon still never looks inside one. (The first
  pass moved two of the three and left Layer 3's table spelling its own; a review caught it, and a
  coincidence that held is now a dependency that cannot drift.)
- **`failed` is a status of its own,** above "needs you" in the rollup. "Your agent is rate-limited"
  and "your agent is waiting for you" are not the same news, and the second one is answerable.
- **Cancelling is caught by the emulator, not by a hook,** because no hook fires when someone
  presses Esc. `wf-screen` now scans `OSC 9;4` out of the byte stream — a 100-line state machine,
  not a search, because the sequence can split across two reads. Layer 4 is handed `busy: bool` and
  still never sees a grid. *(The mechanism works end to end and is tested there. What T11 later
  found is that Claude Code never sends the sequence, so nothing arrives through it — see the
  "not done" list below.)*
- **A cancelled turn is marked as read.** You pressed Esc, so you were looking; a green "done, and
  nobody has seen it" dot would be a lie about the only person involved.
- **Putting a worktree away is not on a key.** It is the one thing in the app that cannot be undone,
  so it is in the jump list, it asks first, and `y` answers it — not Enter, which is the key people
  press to get through a dialog.
- **Resume makes a new row rather than restarting the old one.** Rebinding a live pane to a second
  process is Layer 2's `session_installs`, which is not built; a row whose screen quietly becomes a
  different process's is worse than an honest second row.
- **Attaching to a session marks it read.** That is the mechanism behind "done, seen": looking at
  a finished session is what stops it being news. It is a small change to the M3 attach path, and
  the only place the daemon's own handling of a request touches the status machine.
- **The daemon has one timer, at 60s,** for releasing a `Stop` held on subagents that never
  reported back. Everything else is an event. A held stop is released after 30 minutes — nebula's
  number, and the right order of magnitude.

**Found by running it against the real thing.** The shell-standing-in tests all passed while the
real CLI would not start at all. Three findings, each of which cost a live run:

1. **Following the shim is not optional on Windows.** Resolving `claude` to `claude.cmd` is half a
   fix. A batch file cannot be executed directly, so Windows runs it through `cmd.exe /c <command
   line>` — and `cmd` strips the outer quotes off a line that begins with one and does not end with
   one, which is *every* launch that has arguments. The path then breaks at its first space:
   `'C:\Program' is not recognized as an internal or external command`, and the session is gone in
   two seconds. The shim says where to go — npm writes a single `%dp0%`-relative line naming the
   real program, which for Claude Code is an ordinary `.exe`. Follow it, and `CreateProcess` starts
   it with no shell, no quoting and no `cmd` anywhere.
2. **A directory the CLI has not seen before opens with a trust prompt**, and nothing is reported
   until it is answered — the row sits idle and the pane holds the question. **This is every new
   worktree**, since each one is a new directory, so it is the first thing a person will meet after
   "new task". `--help` confirms it is interactive-only: the dialog is skipped when stdout is not a
   TTY, which is exactly what our PTY is not. We leave it alone. The alternatives are worse: the
   only way to pre-trust a directory is to write to a file Claude Code owns, which D4 exists to
   forbid, and the only way to answer it for you is to read the screen, which this layer exists to
   avoid. The pane is where a person would look anyway.
3. **A full-screen TUI asks for application cursor keys.** The live test answered "No, exit" by
   accident, because it sent `ESC [ B` for Down where the child wanted `ESC O B`. The app's own
   encoder gets this right (M3.4); a test holding raw bytes had to learn it.

**Found by review, before any of it was called finished.** Two agents went over the code and the
entry above — one for defects, one for whether this document is true. Between them, eight things
worth the name, all fixed here rather than recorded as known:

- **The status machine was never told the process had ended.** `exited()` existed, was tested, and
  had no caller: the daemon set the row to `terminated` and left the machine thinking it was
  working. So attaching to a session that had finished and then died repainted it "done, seen", a
  late progress byte could paint it green, and a held `Stop` released by the timer half an hour
  later made a dead row bright green. One call, plus a `Gone` guard on every other entry point.
- **Reclaiming a worktree did not kill what was running in it** while any client was attached: the
  only kill was `Session::drop`, and an attached client holds a reference of its own. On Windows
  that is the whole difference between removing a checkout and not. It is an explicit `kill()` now.
- **Cancelling a turn with a subagent out left the row yellow for ever.** The progress guard asked
  "is the subagent set empty?" when the question is "was there a `Stop` to hold?" — and a cancel
  fires neither a `Stop` nor a `SubagentStop`, so nothing ever cleared it. The exact bug the signal
  was added to prevent, pinned as correct by its own test.
- **The hook listener read without limit before authenticating.** No timeout on a connection, no
  cap on the request line, no cap on concurrent connections: one local process could hold tasks and
  buffers open indefinitely, all before the token was checked. Now on a clock, with the head capped
  and a POST required.
- **`resume` leaked a token and its settings file** when a launch failed, where `start_agent`
  unwinds carefully. And **a daemon shutdown left every live agent's settings file behind**,
  contradicting the sentence in this document about nothing of ours outliving a session.
- **Following the npm shim could resolve to `node.exe` and drop the script.** Claude Code ships a
  real binary so it does not bite today, but the standard shim for a JS package names the
  interpreter *and* the script, and node sits beside the shims on this machine — so the launch would
  have become `node --session-id …` and died with nothing anyone could act on.
- **A finished session would have gone red a minute later.** Claude's idle notice arrives about
  sixty seconds after a turn ends and the "wants a person" reading is deliberately liberal, so
  every finished row would have been repainted "needs you" — erasing the one signal this is for.
  A turn that has ended is idle, not blocked.
- **The test that proves the subagent gate passed with the gate removed.** It asked whether
  "running" was ever seen, and the prompt at the top of the turn says that much on its own. It
  asserts what the row *settled* on now, and it was checked by breaking the gate on purpose and
  watching it fail.

Also from the review, and also fixed: the ids Layer 3 spells are the wire's own now rather than a
coincidence; a `Stop` after a `StopFailure` no longer talks a broken turn into a finished one; the
form cannot index an empty field list; a burst of errors replaces one panel rather than stacking;
the OSC scanner no longer loses a sequence after a doubled escape; and the confirmation for putting
a worktree away says that uncommitted work goes with it, which it always did.

**~~A row was an agent only after its child had started talking~~ — fixed 2026-09-25.** Not off
anybody's list: the Ubuntu runner failed a test that had passed an hour earlier, right after two
commits that touched the path it exercises, and the first job was to find out whether we had just
pushed a regression. We had not. The race was older than both, and was reproduced on the commit
before them.

**What it was.** Starting a session spawns the child *and* its reader thread together, and the
agent was registered in the daemon's map only after that returned — two map inserts later. In
between, the child is running and being read, and anything it says is looked up, not found, and
**dropped without a word**. A child whose only progress signal comes out in its first instants
leaves its row saying `fresh` for ever.

**Why nobody saw it for a month.** On Windows the test child is PowerShell, which takes most of a
second to say anything; on Linux it is `sh` and `printf`, which answer in microseconds. Nothing
about the runner changed — it lost a race it had been winning. The natural rate is unmeasurable
from a desk, which is why this is the second thing in two days that only a pushed branch could find.

**The consequence worth recording is not the one the fix was found by.** A dropped progress signal
costs a stale row, and no shipped agent sends one today (T11). The same hole on the *exit* path
costs more: a child that died inside the window never told its machine, so a fresh machine was
installed over a row already marked terminated — and because the reader is still draining behind
the waiter, a buffered progress byte arriving afterwards would take that machine to working and
**repaint a dead session as running**. The guard that refuses exactly this is the one the missing
registration bypassed. Review found that; the fix was written thinking the cost was a leaked hook
token, which turned out not to be true at all.

**Two things came out of it that outlast it.** The agent is registered before anything is spawned,
so there is no window rather than a smaller one — pinned by a test that holds a lock to freeze the
launch at the old gap rather than racing for it, and that fails deterministically on both
platforms without the fix. And the silent drop is no longer silent: an unknown id now says so, in
words that also cover the case where it is not a bug at all.

**The failure message that cost the evening.** It printed an empty pane as evidence — for a test
that never attaches to a pane, so it was showing a blank starting grid, as twelve other tests in
that file had also been doing. That is fixed at the shared helper rather than at the one test, and
the same failure now reports the child's exit code, whether its output reached the emulator, what
the machine says against what the row says, and the daemon's own line naming the cause.

**Not done, with reasons:**

- **The live end-to-end test is `#[ignore]`d.** It needs the CLI installed and logged in, it talks
  to the network, and it spends tokens. `cargo test -p wf-daemon --test agent -- --ignored` runs
  it, and it passed on 2026-09-23: real Claude Code launched under our PTY, reported on the URL in
  the file we wrote it, and the row went yellow and then green in under six seconds, with nothing
  in the test knowing a hook from a screen.
- ~~**No badge shows how freely a session may act.**~~ **Built 2026-09-25 (T13), on the
  understanding that it distinguishes nothing today.** Every row says `edits`, and will until a
  launch can choose. That was the argument for leaving it deferred and it still holds; it was
  built because Josh asked for it, and this entry is where the argument is kept rather than lost.
  Two things came out of it that are worth having regardless:
  - **The ticket's premise was wrong.** It said every payload already carries `permission_mode`.
    Nothing did — the wire, the tree node, the row and the view all had to grow a field. That is
    the largest surface area in the batch for the least present information, which is the honest
    accounting of it.
  - **The badge reports rather than echoes.** It is read back **out of the argv the harness
    produced**, not off the plan we made, so a harness with no such flag says nothing instead of
    saying what we meant. It also makes the divergence above visible to the eye rather than only
    to a test, which is the one use the badge genuinely has today. The row's fight for room — the
    badge is cut to eight columns and dropped before the name is — is the part that will still be
    worth having when there is a second mode to show.
- **Which model a session is on is shown (2026-10-13), Josh's ask after every launch was moved
  to Opus.** The open session's border says it in its top corner, version and all (`Opus 5.5`).
  A row in the tree is tagged with the model's family (`sonnet`) **only when it is not Opus**:
  every launch asks for Opus, so a tag on every row would be T13's `edits` again, and saying
  nothing until something differs is what makes the odd one out stand out. The model tag comes
  before the freedoms, so it is the last badge dropped when the row runs short of room.
  - **It is what wrote the latest reply, not what was asked for.** The daemon reads the `model`
    off the last `assistant` line of the transcript on the same three-second look that finds
    titles, so a `/model` partway through shows up after the next reply, and a conversation
    started outside the app says what it is on too. Before the first reply the row carries what
    the launch asked for, read back out of the argv the same way as the freedoms: `opus`, the
    alias, which is why the border says `Opus` and not a version for the first few seconds.
  - **The wire carries the CLI's own id** (`claude-opus-5-5`); turning it into `Opus 5.5` is the
    client's job, in the harness, because how a model is named is presentation. A remote host's
    daemon does the reading, so this works over the relay unchanged, and an older daemon that
    sends no model leaves both places blank rather than wrong.
  - **A Fable session's name is coloured too (2026-10-13), Josh's ask.** The tag sits at the end
    of the row, where a scan down the names never looks, so the name itself is drawn in a teal
    no status uses. Coloured text rather than a highlighted row, because a highlighted row is
    what the selection already is; and the colour stays on the selection bar, so a Fable session
    does not turn ordinary the moment you land on it. Which model earns it is the harness's call
    (it answers a colour for the name, or nothing); the theme only owns the hue. Sixteen colours
    on a light terminal have no hue left, so there it shares the accent's blue, and with no
    colour at all it is italic.
- ~~**Nobody has watched Claude Code actually emit `OSC 9;4`.**~~ **Watched 2026-09-24 (T11), and
  it does not.** A recorded session of Claude Code v2.1.281 under our own PTY — two whole turns,
  8,211 bytes, kept as `crates/wf-screen/tests/fixtures/claude-code.120x30.log` — contains no
  `OSC 9` of any kind. Nor does the string `]9;4` appear anywhere in the 240MB CLI binary, so this
  is not a terminal it declined to send it to; it is a sequence the program does not emit.
  **So cancel detection is the part of M4.5 that quietly does nothing, exactly as feared, and the
  symptom is the stuck yellow dot it was written to prevent.** The scanner itself is fine and
  stays: it is correct, it is cheap, and the moment any CLI does emit progress it works.

  What the recording shows instead is that the only thing the CLI says about itself out of band is
  its **window title** (`OSC 0`), and that is not a substitute. The title carries a spinner glyph
  that cycles while a turn runs, but there is no idle form of it — the last frame simply stays up,
  and a frame lands during idle too. "The title stopped changing" is a heuristic with a timeout,
  not a signal.

  The honest options were **T18**: ask the CLI for a hook that fires on cancel, or watch the pane
  for the input prompt coming back, or accept a timeout. **Answered 2026-09-24: the timeout**, and
  built — see *What a cancelled turn looks like* below.

- **And no hook fires either — checked the same day, because nobody here had.** The claim that
  Esc fires nothing came from nebula and was carried into this plan untested. It holds:
  `wf-daemon/tests/agent.rs::what_a_cancelled_turn_reports` launches the real CLI interactively,
  lets a turn get forty numbers deep, writes an Esc, and watches the hook channel for
  forty-five seconds. The pane shows `Interrupted - What should Claude do instead?`. **Nothing
  arrives.** Run twice.

  It is left as a test rather than a note on purpose: the day it starts failing is the day T18
  answers itself for free, and the assertion says so.

  Two things that run found which were not what it was looking for:

  - **The app's own launch opens a modal a person has to answer.** `start_agent_with` launches
    with `bypassPermissions` (Josh's answer of 2026-09-23, agents run unattended), and the CLI
    answers that with a full-screen warning — *"In Bypass Permissions mode, Claude Code will not
    ask for your approval…"*, with `No, exit` selected — that blocks everything until somebody
    presses Enter on `Yes, I accept`. The first prompt sits behind it unread. **This is T3's
    unproven case, and this is the first time anyone here has watched it.** The probe sidesteps
    it by dropping the permission-mode flag through the harness seam, which is what that seam is
    for; the app cannot, and what the app should do about it is T3's to answer now that there is
    something concrete to answer.
  - **The pane says `Interrupted` in so many words**, which is the string option C of T18 would
    key on if it is ever chosen. Worth knowing; still version-brittle, still scraping.
### What a cancelled turn looks like (T18, 2026-09-24)

Nothing reports one. Both halves of M4.5's premise were measured and both are empty: the CLI sends
no `OSC 9;4` (T11) and no hook fires on Esc either. So a row interrupted by hand stayed yellow for
ever, which poisons the one thing the tree is for.

**What is left is the silence, and that is what the row now reads.** A session marked as working
whose screen has shown nothing for a minute stops claiming to be working and says **`stalled`** —
"gone quiet" in the tree, in amber. Decisions in it:

- **It never says "finished".** We do not know that, and a wrong green dot is the bug this product
  exists to prevent. It says the one thing we do know.
- **A minute, measured against the CLI rather than chosen by feel.** A turn in flight redraws its
  spinner several times a second with an elapsed count in it, and keeps doing so through a long
  tool call. A working session silent for a whole minute has stopped working.
- **Not while a `Stop` is held.** There the foreground turn really has ended and the row is yellow
  on behalf of subagents, whose work shows up nowhere near this session's screen. Silence there
  means nothing.
- **The threshold lives in the daemon, not the status machine.** It is the only question in the
  machine that needs a clock and a screen, and the machine has neither by design (`status.rs` has
  no `Instant::now()` in it). What crosses the seam is still a typed fact: this one went quiet.
- **It is not marked read.** A turn cancelled by hand is — you pressed Esc, so you were looking.
  A clock running out is not evidence of anybody.
- **Whatever the agent says next takes it back.** It is a guess, so it has to be cheap to be wrong
  about.
- **Ranked with "needs you"** for the rollup, because both mean the row will not get anywhere
  without you, where a running one will. It is amber rather than red because it is a guess.

`wf-daemon/tests/agent.rs` has the wiring test, and it is there for a specific reason: the machine
has no clock and no screen, so if the daemon ever stopped measuring the silence, every rule in
`status.rs` would still pass and no row would ever move.

**The `OSC 9;4` scanner stays.** It is correct, it costs a byte comparison per byte, and it is the
better answer the day any harness does emit progress. The silence rule is the floor under it.

### What a new checkout costs (T3, 2026-09-24, and the answer)

**A task the app starts now starts working.** It did not before: every worktree this app cuts is a
directory the CLI has never seen, and a directory the CLI has never seen opens on *"Quick safety
check: Is this a project you created or one you trust?"* with `No, exit` selected. Nothing in the
app can answer it, so the row said it had started over an agent that had done nothing and would go
on doing nothing. It is the first thing a person meets after "new task", which makes it the worst
place in the app to be stuck.

**The app now says, of a checkout it cut itself, that it is trusted** — one boolean under the
checkout's path in the CLI's own config, which is what the CLI's own error message offers as the
alternative to answering by hand. Josh decided this on 2026-09-24 and accepted its cost: it is the
first time this app writes into a file the CLI owns, which L4 D4 otherwise forbids. D4 forbids
writing *hooks* into somebody's settings, because that is a clobber-avoidance protocol with an
uninstall story attached; this is one field about one directory we made, written once, at the
moment we make it.

**Three things the ticket did not know, all found before a line of it was written:**

- **There is not one config file; there is one per account.** `CLAUDE_CONFIG_DIR` moves it and on
  this machine it is moved — the personal account's config is not the home directory's. Writing to
  the wrong one would have left the dialog exactly where it was, having edited somebody's file for
  nothing, and it would have looked like the feature simply not working.
- **The key is not spelled the way Windows spells a path.** The CLI resolves the directory and
  forward-slashes it, so its config holds `C:/Users/Josh/Desktop/Workflow`. A backslash key
  matches nothing, silently — the same invisible failure.
- **Trust reaches a worktree from the repository it was cut from.** So for a person's own
  repository, which they have run the CLI in, the answer is already there and this writes
  **nothing at all**. That is not a saving, it is the point: the app touches a file it does not own
  only when there is no other way to start.

All three were watched rather than reasoned about. A throwaway repository, a worktree cut from it,
and the CLI started three times under our own pseudoconsole with nothing else changed: nothing
written and it stops on the dialog; the worktree's key marked and it goes straight to its prompt
with `accept edits on`; the worktree's key removed and the repository's marked and it goes straight
to its prompt as well. M1.6's recorder is what made that a five-minute question rather than an
afternoon, and it cost nothing to run, because the CLI never got as far as a turn.

**Decisions in it:**

- **Only a checkout we cut.** A directory a person pointed us at is theirs. The gate is a field on
  the harness rather than an `if` in the daemon (L4 D5), which is also what keeps a harness that a
  test invented from editing the machine the test runs on.
- **Nothing is ever created.** A config file that is not there stays not there: an app that invents
  the CLI's config is an app guessing at onboarding state it knows nothing about. The dialog then
  appears and a person answers it once, exactly as today.
- **A file we cannot read is never written.** Somebody who hand-edited it into a syntax error
  should find it as they left it.
- **The original is copied into our own state first**, not into theirs. We are already trespassing;
  leaving litter as well is a separate offence.
- **`WORKFLOW_TRUST=off` puts the dialog back**, because the first thing this app does to a file it
  does not own should have a way to be undone by the person whose file it is.
- **Read, modify, rename — and honest about the race.** The CLI rewrites that file constantly while
  it runs and neither of us takes a lock, so a write of ours can still lose one of its writes. What
  the rename buys is that it can only lose a *whole* write, never half a document, and the window
  is the moment between our read and our rename. It happens once, when a worktree is cut, before
  anything is running in it.

*What is still owed:* nobody has watched the **app** cut a worktree and land in a working agent.
Every part is proven — the write against the real CLI under a real pseudoconsole, the wiring by the
suite — but the whole of it, in the app, with a person watching, is T17's sitting.

### What the red dot is actually made of (T20, 2026-09-24, first half)

`PermissionRequest` and `Notification` had never fired anywhere. Every test was headless with no
prompts, so the entire mechanism by which the tree says *which agent wants you* was read out of
documentation and never once seen. That was tolerable while agents ran with permissions bypassed.
Since 2026-09-24 they launch with `acceptEdits`, so it is the main thing the tree is for.

**Before spending a live run on it, the CLI itself was read** (v2.1.282), and the reading was
short. Three corrections, none of which needed a token:

- **`worker_permission_prompt` was missed entirely.** It is a *subagent* asking — which is the
  question nobody is looking at, and therefore the one the red dot exists for most.
- **There is an "answered" side, and we listened for none of it.** Saying *yes* to a permission
  runs the tool, so `PostToolUse` says so and the row goes back to yellow by itself. Saying *no*
  fires `PermissionDenied`, which this app never asked for — so a refused permission left the row
  red over a question that had been dealt with, until the agent happened to do something else.
  `Elicitation` and `ElicitationResult` — an MCP server asking the person a question of its own —
  were invisible for the same reason.
- **The old reading was loose in the wrong direction.** It matched the bare word `permission`, so a
  `permission_granted` would have turned a row red. The ten types the CLI can send are now named
  one by one, and anything unrecognised has to *look* like a question — in phrases, not in words —
  or it is ignored.

Two of the ten are judgement calls and are recorded as such: **`agent_completed`** is good news and
good news is a `Stop`, and **`push_notification`** — the agent deliberately pinging you — is left
out because it can arrive mid-turn, and a row that says "wants you" while the agent is still
working is the wrong kind of wrong.

**And a live run now leaves evidence instead of a memory.** `WORKFLOW_HOOK_LOG=<file>` makes the
listener keep every payload as it arrived, one JSON object per line — **including the ones it
turned away**, because "nothing arrived" and "something arrived and we refused it" are the two
answers a live run is trying to tell apart, and from the row they look identical. Off unless asked
for: the port is reachable by anything local, and a log nobody asked for is a disk anything local
can fill. `hooks.rs` became `hooks/mod.rs` and `hooks/listen.rs` on the way, at the 500-line rule —
the vocabulary, which is the part that has to be right, is now in a file with no HTTP in it. And
`scripts/hooks.ps1` reads the file back: how many of each event, every question and every answer in
order, and **the full payload of anything whose type this app does not place** — which is the
finding rather than the noise, since the set came out of the binary and one we do not know means
the CLI has moved and the dot is a step behind it.

*What is still owed, and it is the whole point:* **none of this has met a real permission prompt
either.** The corrections are better founded than what they replace, because they come from the
program rather than from prose. But a person still has to sit in front of the app, let an agent ask
for something, and watch the row. That is T17's sitting as well, and the recorder is there so the
sitting leaves a file rather than an impression.

- **`StopFailure`, `PermissionRequest` and `Notification` have still never been seen live**
  (**T20**, half answered 2026-09-24 — see *What the red dot is actually made of* above). What
  changed is that the reading of them comes out of the CLI now rather than out of prose, that the
  answered side of a question is listened for at all, and that a live run keeps its payloads. What
  has not changed is that no permission prompt has ever reached this app. The late-notice grace in
  particular was written for a notification nobody has ever received.
- **Nothing resumes after the daemon restarts.** Sessions survive the UI closing, not the daemon
  dying (overview, Josh's answer 2), so this is the decision holding rather than an omission.
- ~~**A worktree we cut is not reconciled against git.**~~ **Done at M2.4 (2026-09-23)**: removing
  one by hand — with git or with `rm -rf` — takes its row within two seconds, and one cut by hand
  gets a row.
- ~~**Ownership does not survive a daemon restart.**~~ **Done at M2.2 (2026-09-23)**: the store
  keeps `ours` on the row, so a worktree this app cut yesterday can be put away today. Adoption
  still marks anything it *finds* as not ours — correctly, since it cannot tell — but it no longer
  meets its own checkouts as strangers.
- **The token is not from a cryptographic generator.** `rand.rs` says so about itself: it draws
  from the standard library's hash seed, which is OS-seeded but shares entropy between successive
  draws in a thread. For a 128-bit bearer token over loopback that lives as long as one session,
  that is the right amount of machinery; it is one file to replace if that judgement changes.
- ~~**A detached worktree is never adopted.**~~ **Fixed at M2.4 (2026-09-23), and it was worse than
  this said.** Under startup adoption a detached checkout merely got no row. Under the reconcile the
  same blind spot *removed* one: a worktree we cut went invisible the moment its HEAD detached —
  which is what `git rebase`, `git bisect` and `git checkout <sha>` all do — so the sweep killed the
  agent working in it and forgot that the checkout was ours. A checkout with no branch is now named
  after its HEAD, the way git names it.
- ~~**Nothing has watched the interactive first launch succeed.**~~ **Half answered 2026-09-24
  (T3).** The trust prompt is no longer something a test has to answer: a checkout we cut says so
  in the CLI's own config before the CLI starts, and an interactive launch in a fresh worktree was
  watched going straight to its prompt. What is still unwatched is the *app* doing it — the live
  tests drive the daemon, not the tree — which is T17's sitting.

**~~The agent tests ran fifteen daemons and shut none of them down~~ — fixed 2026-09-30 (T27),
and the ticket was wrong about why it mattered.** `tests/agent.rs` is gone. In its place a shared
`tests/harness/mod.rs` and four files split on the crate's own seam: `agent_reporting.rs` (hearing
from a session — hooks moving a row, the progress byte off a real child's screen, a client reading
a row, the silence timer, a report with the wrong token), `agent_tending.rs` (what is done to a
live one), `agent_restart.rs` (starting one again), and `agent_live.rs` (the two that launch the
real CLI and spend tokens, both `#[ignore]`). Split by question, not by size — 91 lines in one
file and 238 in another — so the test that fails names the question that broke.

**The real bug was not the missing `shutdown()`, it was that asking was never going to be enough.**
Dropping the `oneshot` sender is what `wf_daemon::run` waits on, and `run` is a spawned task — a
`#[tokio::test]` stops polling its tasks the instant the body returns, so the `shutdown()` at the
end of `run` was never reached, not once, in any test in the file. Each test now holds a guard
whose `Drop` asks **and then does the same work synchronously, on that thread**, on every path out
including a panic. T23's launch test is the shape, minus its disarm: there is nothing conditional
here, the daemon is always ours and always needs ending.

**One source change came out of it.** `Daemon::shutdown` calls `session.let_go()` on each session
after stopping it, rather than leaving the pseudoconsole to whichever reference drops last. An
attached client holds a reference of its own, so a session stopped with somebody watching kept its
terminal — and on Windows a pseudoconsole is a console host *process*. It is also a straighter
reading of what `shutdown`'s own doc comment already promised.

**Three places the ticket was wrong, which is the part worth keeping:**

- **The load it describes was never there.** "Fifteen daemons and none shut down" is literally true
  about `shutdown()`, but the consequence does not follow: `Drop for Session` already killed the
  child and its hold when the last reference went, and that went with each test's guard. Peak extra
  console hosts during a run, sampled every 80ms: **7–10 before, 7–11 after** — bounded by the
  test-thread count, not the test count, both before and after.
- **"One `sleep` from the slowest thing in CI" was not true either.** The file ran in 2.1–2.4s
  here, against `wf-daemon/tests/projects.rs` at 6.2s and `wf-tui/tests/link.rs` at 5.4s. It was
  fourth or fifth.
- **What outlived the process was transient rather than leaked.** 0–8 orphaned console hosts at a
  1.5s settle, **zero** at 6s — Windows reaps them. The first round of measurement read the 1.5s
  number as a leak and it is not one. (Two traps for anybody measuring this: the daemon's own
  escapee check starts a `powershell.exe` with a WMI query behind it, so naive process counting
  picks those up; and a control run with no tests at all produced more ambient `sh.exe` than the
  tests did.)

**The leak that is real is on disk, and the ticket does not mention it.** Every test minted
`%TEMP%\workflow-test-{name}-{pid}\` and never removed it, and the pid changes every run. One run
left 18 directories; **this machine had 4,256** when the work started. One run now leaves none.
The rest of the suite still does it, which is **T31**. And
`a_task_gets_a_checkout_of_its_own_and_gives_it_back` ended with a `remove_dir_all` that on Windows
could never succeed, because the daemon's first session was still sitting in that repository as its
working directory — failing silently every run since it was written.

**The wall time got worse and it belongs on the record rather than buried: 2.1s → 4.3s.** Almost
none of that is the shutdown; it is that cargo runs test *binaries* one after another, so three
files cannot overlap the way fifteen tests in one file did. `WORKFLOW_GRACE_MS=400` in the harness
is what kept it from being 7.5s — the stand-in child is `cmd`/`sh` at a prompt, which ignores the
interrupt, so every teardown otherwise walks the full escalation; the live tests deliberately do
not get it, because Claude Code *does* answer an interrupt and deserves the real grace. If 2.2
seconds is judged too much, the cheap reversal is folding `agent_restart.rs` into
`agent_tending.rs`.

*Not done:* **none of this is evidence until it is pushed** — "What a desk cannot tell you" is
about this exact file, and twelve green rounds on an idle Windows desk say nothing about a loaded
runner. Linux has seen none of it, and the shortened grace changes the escalation's timing there
too. `Daemon::end_sessions` still has the shape `shutdown` had, which is **T33**. And the 4,256
leftover directories are still on the machine.

**~~The findings are pinned to one build of the CLI and nothing says so~~ — fixed 2026-09-30
(T22), and the ticket undercounted in three directions.** There is one table now,
`wf-agent/src/known/findings.rs`, with a row per load-bearing fact about Claude Code. Each row
says the ticket it came out of, **the build it was read off**, the day somebody looked, the files
in this tree where the fact is spent, **what a person sees when it has stopped being true**, and
how to look again. Somebody arriving with a dead red dot reads one file and finds the sentence
"a new `notification_type` nobody has placed: the red dot misses a question", the build that list
came off, and the grep that re-answers it.

**The version turns out to be free, which the ticket assumed it was not.** It worried about the
cost of shelling out to `claude --version` — a few hundred milliseconds against a 245 MB binary,
on the thread with a session to start. It is never run. The launch already walks the npm shim to
`…/node_modules/@anthropic-ai/claude-code/bin/claude.exe` — the Windows trap `harness.rs` exists
for — and `package.json` two directories above that holds the version in 1.5 KB. So the expensive
option never needed weighing. A CLI installed some other way reports `Unknown`, with
`claude --version` named in the line so a person can spend the half second we will not.

**Two moments send somebody to the table, both to `daemon.log`, neither able to fail anything.**
The first launch of a daemon's life, when the installed CLI is not the build the findings came
off — one small file read, then a relaxed atomic load for ever after. And **a `Notification`
carrying a type neither list places**, said once per distinct value and capped at sixteen. The
second is the better signal and the ticket does not ask for it: a version differing is a *reason
to look*, where a payload the code cannot place is **the symptom itself, at the moment it bites**,
naming the fact that has moved. Nothing is ever refused over a version; `Moved` is documented as
the ordinary case and its log line says so.

**Three structural tests keep the table honest** (`wf-agent/tests/known.rs`), none of which can
fail merely because the CLI is newer: every row says enough to act on; **every file a row names
still exists**, so a rename cannot orphan a row; and **a version string named anywhere else in
these two crates' `src` that the table does not hold fails the suite by name**. That last one is
the rule this ticket is really about — scattering `v2.1.282` through the prose is how the
provenance was lost the first time — and it was verified to bite, with a stray `v9.9.9`.

**Where the ticket was wrong:**

- **It was two builds, not one.** T11 was read off **v2.1.281**, T20 and T3 off **v2.1.282**. A
  one-digit slip, in a ticket about facts whose whole problem is one-digit slips.
- **It names three findings; there are eleven, and the worst are not among the three.** The hook
  spike's facts — that `"type":"http"` hooks exist, that `--settings` hooks *merge* with the
  user's own, and that **`background_tasks` is empty on `Stop` and a true list on
  `SubagentStop`** — have **no version recorded at all**, not even a wrong one. The green dot
  rests entirely on the third of those. The launch flags and the Windows npm layout are
  unversioned too. All five carry `unknown`, which is this repo's own convention from a fixture
  `.recipe` (T19) and tells a reader those facts are *less* anchored, not more.
- **Three of the eleven cannot be detected in either direction.** A renamed hook event, a changed
  trust-key spelling and a moved config path all fail by *nothing happening*. No check can see
  them, which is why the table's symptom column was weighted over its version column.

**The installed CLI is 2.1.286 — four to five patch releases past the findings — so the feature
demonstrated itself on its first day.** All three named findings were re-checked against it **by
grep, the same method T20 used, and none was re-pinned**: no `]9;4` anywhere in the binary, all
ten `notificationType` literals present with no additions or removals and the ask/don't-ask split
unchanged, and the trust keys still there. **Re-pinning was declined on purpose** — a grep is
weaker evidence than a watch, and the behavioural halves (forward-slashing, trust descending to a
worktree, a real permission prompt) can only be re-anchored by T17's sitting. Recording a stronger
claim than the evidence supports is the exact failure the table exists to prevent.

**What the re-check turned up is the real finding of the day: the CLI declares 33 hook event
schemas and this app asks for 13.** Three of the twenty look load-bearing — `TeammateIdle`, which
on its name is close to the signal T18 invented a one-minute silence to stand in for;
`PostToolUseFailure`, which if `PostToolUse` does not fire for a failed tool is the same hole T20
fixed on the *denied* side; and `TaskCreated`/`TaskCompleted`, possibly a better subagent gate
than our own live-id set. **Whether these are new since 2.1.282 or were simply never looked for
cannot be told from here**, and it is not guessed at. That is **T34**.

*Rejected, with the arguments kept:* a `npm_package` field on `Harness` was built and then
reverted — it breaks five exhaustive struct literals in `wf-daemon`, but the better reason is that
`Harness` is the shape of a *launch* and this is the shape of what we *know*, and the two rot on
different clocks. A test that fails on a version mismatch would fail on every machine with a newer
CLI and prove nothing on CI, which has no Claude Code at all. And a `// read off v2.1.282` comment
per fact is what already existed: true where each one stands, findable by nobody who arrives with
a symptom rather than a file open.

*Not done:* **the notice reaches `daemon.log` and nowhere else** — a row in the app needs
`wf-core`, `wf-daemon` and `wf-tui`, which is **T36**. Nothing is wired into daemon startup, on
purpose: a daemon that launches nothing has nothing to warn about, so the check rides on the first
launch and costs no edit outside `wf-agent`. There is no script to print the table against the
installed CLI. And the Claude Code fixture `.recipe` still says 2.1.281, left alone because that
is T19's mechanism and it names its own version already.

---

## Seams

### Consumed from Layers 1–3

**From Layer 1 (PTY/emulator)** — I need exactly four things, and want nothing else:
```rust
// spawn: program is an already-resolved absolute path (Layer 4 resolves it, see risks)
SpawnSpec { program: PathBuf, args: Vec<String>, cwd: PathBuf, env: Vec<(String,String)>, cols: u16, rows: u16 }

// events, typed — never "here is the screen, go look at it"
enum PtyEvent {
    Exited { code: Option<i32> },
    Progress { busy: bool },   // parsed from OSC 9;4 — ASK: please add this
    Title(String),             // OSC 0/2, optional
}

fn write(session, bytes: &[u8]);   // bracketed paste is Layer 4's job to compose
```

**From Layer 2 (daemon)** — a loopback HTTP endpoint I can hang `POST /hooks/<agent-id>` off,
a per-session bearer token, persistence for `{agent_id, session_uuid, harness_id, worktree_id,
status, last_message}`, and a path for my own state dir (where per-session settings files live).

**From Layer 3 (TUI)** — nothing. Layer 3 consumes `AgentStatus` and calls
`send_prompt`/`create_agent`/`remove_worktree`. Status→colour mapping is Layer 3's.

### The extension point: a harness definition

Shape, deliberately small. Built-in rows compile in; a `harnesses` map in config merges over them
by id, so a user can repoint `program`, rename a flag, disable a row, or add a whole CLI.

```rust
struct HarnessDef {
    id: String,              // "claude"
    label: String,           // "Claude Code"
    program: String,         // "claude" — resolved to an absolute path at launch
    enabled: bool,

    model_flag:       Option<String>,   // "--model"
    effort_flag:      Option<String>,   // "--effort"
    resume_flag:      Option<String>,   // "--resume"      (None = boots fresh, id ignored)
    session_id_flag:  Option<String>,   // "--session-id"  (None = we must discover the id)
    settings_flag:    Option<String>,   // "--settings"    (None = no hook channel)
    system_prompt_flag: Option<String>, // "--append-system-prompt"
    permissions_flag: Option<String>,   // "--dangerously-skip-permissions"
    extra_args: Vec<String>,

    status: Option<StatusDialect>,      // None = process-level status only
}

enum StatusDialect { ClaudeHooks }   // exactly one variant until a second harness earns another
```

```toml
# config.toml — adding a CLI without recompiling
[harnesses.my-agent]
label   = "My Agent"
program = "my-agent"
model_flag = "--model"
resume_flag = "--resume"
# no `status` → this row gets a grey/process dot, by design
```

**Deliberately NOT in the seam:**
- **No enum-of-known-harnesses that behavior branches on.** Identity may be a string id; behavior
  resolves to a `HarnessDef` first. (Nebula's own note: "Behavior never branches on it directly
  anymore; it resolves to a descriptor first.")
- **No per-harness catalogue of model ids.** Nebula ships hardcoded model lists per CLI plus two
  runtime catalogue scrapers. They rot in weeks. Let the user type a model string; validate nothing.
- **No shell.** Not for launching, not for hooks, not for `command -v`. Layer 4 resolves an absolute
  program path and hands Layer 1 a real argv. This is the load-bearing cross-platform decision.
- **No screen access.** Layer 4 never reads the emulator grid. If Layer 4 needs something the screen
  knows, Layer 1 turns it into a typed event first.
- **No transcript parsing.** `transcript_path` arrives in every hook payload and it is tempting.
  The JSONL format is internal and changes between versions **[docs]**. The hook payload already
  carries `last_assistant_message` on `Stop` **[verified]** — that is the 90% case, for free.
- **Custom hook dialects are not configurable.** A config-defined harness cannot define its own
  status parsing. That is Rust, not TOML.

---

## Cross-platform risks

Nebula is **macOS/Linux only** (its README badge says so; the code is full of `nix::unistd::setsid`,
`sh -lic`, `/bin/sh`). There is no Windows prior art in the reference. Every item below is ours.

**1. `Command::new("claude")` does not work on Windows. [verified — this is the big one.]**
Josh's install is npm-shimmed:
```
C:\Program Files\nodejs\claude.cmd          ← the real entry point
C:\Program Files\nodejs\claude.ps1
C:\Program Files\nodejs\claude              ← an extensionless sh script; CreateProcess cannot run it
C:\Users\Josh\AppData\Roaming\nvm\v22.2.0\claude.cmd   ← and nvm has a second copy
```
Windows `CreateProcess` only appends `.exe`, so a bare `"claude"` either fails or finds the
unrunnable extensionless file. **Layer 4 must do its own PATH + `PATHEXT` resolution** and hand
Layer 1 an absolute path. Two further traps: spawning a `.cmd` routes arguments through cmd.exe's
parser (the BatBadBut class of quoting bug — Rust's std escapes for this since the CVE-2024-24576
fix, but *only* if it knows it's a batch file), and nvm means the resolved binary can move between
node versions, so cache the resolution for minutes, not forever.

**2. Detection cannot use a login shell.** Nebula probes with `$SHELL -l -i -c 'command -v claude'`
because macOS GUI apps inherit a thin PATH. Windows has no equivalent and the process PATH is
already right. Use the same PATH+PATHEXT walk as (1) — one code path, `cfg`-free.

**3. Hook execution shell — avoided, not solved.** If we used command hooks, the shell would be
machine-dependent: **[verified]** on this machine Claude Code ran a hook command under
`/usr/bin/bash` (Git Bash) — a command containing `C:\Windows\System32\cmd.exe` failed with
`C:WindowsSystem32cmd.exe: command not found` because bash ate the backslashes. **[docs]** says the
Windows default is PowerShell when Git Bash is absent, falling back to Git Bash when present. So the
same JSON produces different behavior on two Windows boxes. HTTP hooks (D1) sidestep this entirely.
If we are ever forced back to command hooks, use **exec form** (`"args": [...]`, no shell) pointed
at our own `.exe` — exec form cannot launch `.cmd`/`.bat` **[docs]**, which is fine for a binary we
ship.

**4. Path handling.** Hook payloads return Windows paths with escaped backslashes
(`"C:\\Users\\Josh\\…"`) **[verified]** — parse as JSON, never as text. Worktree paths that we
*generate* should use forward slashes where they cross into a shell or a JSON config (Josh's own
working hooks use `C:/Users/Josh/...`). `MAX_PATH` is a live risk: `<repo>-worktrees/<long-branch>/`
plus deep `node_modules` blows 260 chars; prefer short branch-derived dir names and be ready to
enable long paths.

**5. Claude Code's config dir is not `~/.claude`.** **[verified]** on this machine
`transcript_path` points at `C:\Users\Josh\.claude-accounts\personal\projects\…` — Josh runs
per-account config dirs via `CLAUDE_CONFIG_DIR`. Never hardcode `~/.claude`; read the env var, and
prefer the `transcript_path` the payload hands us over anything we compute.

**6. `git worktree` on Windows — works, but removal doesn't.** Creation is fine and identical.
Removal is the Windows-specific hazard: **a running process's current directory locks that directory
on Windows.** If an agent's cwd is inside the worktree, `git worktree remove` fails with a sharing
violation, and so does `rm -rf`. Antivirus and editors add the same failure non-deterministically.
Mitigation, all three: kill the session and wait for the PID to exit *before* removing; retry with
backoff; always finish with `git worktree prune` so a half-removed checkout doesn't leave a stale
registration. Also: Windows filesystems are case-insensitive, so branches `Feat/X` and `feat/x` map
to the same directory — sanitize and collision-check branch-derived paths.

**7. CRLF and symlinks in fresh worktrees.** A new worktree inherits `core.autocrlf`; a repo that
was cloned on Linux and is being worked in on Windows can show an entire tree as modified the moment
the worktree is cut. Not our bug, but it will look like our bug. `core.symlinks=false` (the Windows
default without developer mode) means symlinked files in a worktree come out as text stubs.

---

## Recommended cuts

### Never build

1. **PR rows / the GitHub PR browser** (`pull_request.rs`, `pr_cache.rs`, `pr_preview.rs`,
   `pr_scope.rs` — ~3,200 lines) — a second, worse `gh` client welded to a terminal multiplexer.
2. **The issues modal** (`issues.rs`, 2,869 lines) — same argument, and issue triage is not a thing
   you do while watching four agents.
3. **Cloud sessions, `nebula ssh`, tunnels** (`tunnel.rs`, `browser.rs`, `pty/cloud.rs`) — a whole
   distributed-systems problem bolted onto a local tool.
4. **Update checks and self-upgrade** (`upgrade.rs`, the footer `⇡ vX.Y.Z`, `NEBULA_UPDATE_CHECK_SECS`)
   — we are the only user; `git pull && cargo install --path .`
5. **Session-title sync** (`session_title.rs`, 501 lines) — nebula reverse-engineers Claude's
   `custom-title.json` sidecar and races a file watcher against PTY title bytes, all to name a row.
   `claude -n <name>` sets the name at launch **[verified]**. One argv element replaces the file.
6. **Auto-title by prompt injection** — nebula injects "[nebula] run `nebula rename <title>`" into
   the model's context on every `UserPromptSubmit` and adds four `permissions.allow` rules so it
   won't prompt. It spends the user's tokens and pollutes their transcript to fill in a label. Name
   the row from the first prompt's first six words locally, for free.
7. **The `nebula worktree` / `nebula spawn` / `nebula open` agent-facing CLI and its
   appended-system-prompt guidance** (`sibling.rs`, `open_files.rs`, the `CLAUDE_WORKTREE_GUIDANCE`
   blocks) — hundreds of words of system prompt on every launch, teaching the agent to drive our
   tool. Every one of those words is paid for on every request. The human can press a key.
8. **Worktree create/delete hooks** (`worktree_hooks.rs`) — a user-supplied executable run on
   worktree create/delete, configured via `git config nebula.worktreeCreateHook`. Real need (dev
   server ports, docker projects), zero current users, and it's the kind of thing that's easier to
   add correctly later than to remove.
9. **Agent presets** (`agent_presets.rs`, `preset_overlays.rs` — ~2,100 lines) — saved
   kind+model+prefix+postfix launch templates with their own picker, JSON store and forward-compat
   merge logic. A config default and a text box cover 100% of it.
10. **`claude --bg` / background-session detection** (`claude_bg.rs`) — nebula probes
    `<config>/jobs/<short-id>/` and shells out to `claude agents --json` to notice that a session
    backgrounded itself and must be `claude attach`ed instead of `--resume`d. Don't run background
    sessions inside a supervisor whose whole job is to be the supervisor.
11. **Cursor / Pi / Muse harness rows, and the Pi TypeScript extension**
    (`nebula_pi_extension.ts`, `cursor_catalogue.rs`, `claude_catalogue.rs`) — three more hook
    dialects, three more model catalogues, three more sets of CLI quirks. See Q1.
12. **Model/effort catalogues scraped from `--list-models` and `availableModels`** — a free text
    field does not go stale.
13. **The prompt-history panel** (`prompt_history.rs`) — "what was this session last asked to do"
    is answered by the row's name plus `last_assistant_message`, both of which we get free.
14. **The in-TUI markdown renderer, syntax highlighter, diff tree and file tabs**
    (`markdown.rs`, `syntax.rs`, `diff_tree.rs`, `file_tabs.rs`, `git_diff.rs`, `tree_browser.rs` —
    ~4,500 lines) — Layer 3's problem, but flagging it here because it is where nebula's line count
    actually went. Josh has an editor.

### Maybe later

- **Prompt queue / next-turn box** — genuinely good, but only once `Done` is trustworthy (M4.5).
- ~~**Agent-initiated worktree creation**~~ *(M3.31: `start_session` with a branch)* — "do this in a worktree" as a tool the agent can call.
  Nice once the human-driven path is solid; it's #7 above done in five words instead of a paragraph.
- **Subagent-aware status** — required if Josh uses the Task tool heavily (he does). Deliberately
  deferred to M4.5, not cut.
- **Harness config file (M4.6)** — gated on Q1.
- **Resume-after-daemon-restart** — reconnect to a `Disconnected` session. Needs Layer 2 to decide
  whether PTYs survive daemon restarts at all; don't design it from here.

---

## Open questions for Josh

**Q1 — Which harnesses beyond Claude Code actually matter?** *(Biggest single lever.)*
If the answer is "only Claude Code", D5 collapses: no `HarnessDef` table, no config merging, no
`StatusDialect` enum, no M4.6 — roughly a week saved and a lot of indirection never written. If the
answer includes Codex, the table stays and Codex needs its own hook dialect (~3 days). "Maybe
someday" should be treated as "only Claude Code"; the table is easy to add later and the seam above
is designed so that's true.

**Q2 — Do you want to see permission prompts, or skip them?** — **answered 2026-09-23: skip them.
Reversed 2026-09-24: see them.** Sessions launch with `acceptEdits`, not `bypassPermissions`: an
agent is free to change files in the checkout it was given for that purpose, and is asked about
everything else. So `Waiting` — the red dot — is back to being a real state that happens often,
which is what the late-notification grace was written for and what M4.2 was always demonstrating.

Two things went into the reversal, and only the first is the reason. Josh asked for it. What made
it easy was **T3**: bypass mode cannot be entered without a person accepting a full-screen
disclaimer, once per account, and nothing in the app could answer that — so the mode chosen for
running agents unattended was the one mode an unattended agent could not start in. Dropping it
takes a whole dialog off the launch path for free. The per-directory trust question is untouched
and is what is left of T3.

The cost is real and is the point: an agent that would have run straight through now stops and
waits, and its row says so.

**The reversal only reached one of the two doors, and nobody noticed for a day.** Starting a task
asked for `acceptEdits`; **picking one back up went on asking for `bypassPermissions`** until
2026-09-25, because the two launch paths each spelled a mode of their own and only one of them was
edited. So resuming a session walked into exactly the disclaimer the reversal had just taken off
the start path — a full-screen warning nothing in this app can answer — and the task sat there. It
was found by hand, not by a test, and it is a good argument for the shape of the fix: **neither
path spells a mode any more.** The freedoms come with the plan, so forgetting is safe and asking
for something else is an act of commission. On top of that a test says the one thing a default
cannot: that the mode is `acceptEdits` and never bypass, with the reason written as a wall rather
than a preference, because otherwise the bug returns in a one-word edit with a green suite —
which review demonstrated it did.
If sessions launch with `--permission-mode bypassPermissions`, `Waiting` almost never happens and
the red dot loses most of its value — the product becomes "yellow vs green". If you want the red
dot to be the point, sessions must run with prompts on, which means M4.5's late-notification grace
matters a lot more. This changes what M4.2 is even demonstrating.

**Q3 — Worktree-per-task, or several sessions in one checkout?**
M4.3 is 3 days and drags in every Windows filesystem risk in this document. If most of your work is
actually "three agents in the same repo", worktrees become an optional mode and M4.3 drops behind
M4.4/M4.5.

**Q4 — Should the tool adopt sessions it didn't launch?**
Everything above assumes we launch the agent, so we mint the session id and own the hook channel.
Adopting a `claude` you started in Windows Terminal means discovering its id, and getting hooks into
it means writing to your `settings.json` — which reintroduces every clobber problem D4 deletes. My
strong recommendation is **no**: if it's not ours, it doesn't get a dot. Confirm.

**Q5 — Interactive PTY only, or also headless?**
`claude -p --output-format stream-json --include-hook-events` gives a fully structured event stream
with no PTY, no emulator, no scraping — a much simpler product for "fire off a task and tell me when
it's done", but no live screen to look at or type into. If you want a "background task" mode
eventually, say so now; it changes whether Layer 1 is on the critical path for every feature.

**Q6 — `background_tasks` spike: worth half a day before M4.2?** — **answered: yes, and it was the
half-day that paid for itself.** See D2 above.
Per D2, the answer decides whether subagent gating is ten lines or four hundred. I'd do it first.
