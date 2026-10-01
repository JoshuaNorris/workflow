# Layer 1 — Foundation

## What this layer is responsible for

Everything between "a child process" and "a screen you can look at": spawning a program under a
pseudo-terminal on Windows (ConPTY) and unix, reading and writing its byte stream, resizing it,
turning that stream into a screen with scrollback, and killing it and every descendant cleanly.
It also owns the mechanism by which a session outlives the UI — which process holds the PTY and
where the screen state lives.

It knows nothing about projects, worktrees, agents, IPC or rendering. It hands the layers above a
`Session` and a `Screen`, and nothing else.

> All version numbers, dates and source quotes below were checked live against crates.io, the GitHub
> API and the actual crate/repo source on **2026-09-21**. Where something could not be verified it
> says so.

---

## Key decisions

### D0 — The ConPTY flags premise in the brief is wrong, and the correction changes the plan

This is the first thing to settle because two other decisions hang off it.

**Verified in `wezterm/wezterm:pty/src/win/pseudocon.rs` (read directly):**

```rust
pub const PSEUDOCONSOLE_INHERIT_CURSOR:   u32 = 0x1;
pub const PSEUDOCONSOLE_RESIZE_QUIRK:     u32 = 0x2;
pub const PSEUDOCONSOLE_WIN32_INPUT_MODE: u32 = 0x4;
#[allow(dead_code)]
pub const PSEUDOCONSOLE_PASSTHROUGH_MODE: u32 = 0x8;
// ...
(CONPTY.CreatePseudoConsole)(size, input, output,
    PSEUDOCONSOLE_INHERIT_CURSOR | PSEUDOCONSOLE_RESIZE_QUIRK | PSEUDOCONSOLE_WIN32_INPUT_MODE,
    &mut con)
```

So portable-pty **does** pass `RESIZE_QUIRK` and `WIN32_INPUT_MODE` — three of the four. (The flag
values in the brief were transposed: `RESIZE_QUIRK` is `0x2`, `WIN32_INPUT_MODE` is `0x4`.)

**But the bigger correction: Microsoft deleted all three of those flags from ConPTY in 2024 and made
their behaviour unconditional.** Verified against `microsoft/terminal` `main` and commit history:

| Flag | Fate |
|---|---|
| `PASSTHROUGH_MODE` (0x8) | Removed **2024-03-28** (PR #16954). PR **#17510** (merged 2024-08-01) deleted `VtEngine` entirely: *"any VT output that an application generates will now be given to the terminal unmodified."* Passthrough is now **the default**, with no flag. ~20× throughput improvement through ConPTY. |
| `WIN32_INPUT_MODE` (0x4) | Removed **2024-06-26** (PR #16916). Replaced by **in-band negotiation**: `src/host/VtIo.cpp` now unconditionally writes `\x1b[c` `\x1b[?1004h` `\x1b[?9001h` at startup — *ConPTY asks you* for win32-input-mode. |
| `RESIZE_QUIRK` (0x2) | Removed **2024-08-01** (PR #17510). Behaviour unconditional. |
| `INHERIT_CURSOR` (0x1) | **Still live, and the only flag Microsoft has ever documented.** |

Three consequences that drive the rest of this document:

1. **`PSEUDOCONSOLE_PASSTHROUGH_MODE` is now a live footgun.** Bit `0x8` was **reassigned** to
   `PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES`. `ConptyCreatePseudoConsoleAsUser` does no flag validation.
   Anyone who "modernises" our PTY layer by un-`dead_code`-ing that constant will silently switch the
   pseudoconsole's text measurement, with no error and a very confusing bug. **Never set 0x8.**
   Delete the constant from any fork we make.
2. **`INHERIT_CURSOR` is a hazard we must handle.** It makes ConPTY emit a DSR-CPR on startup and
   **block until something answers `\x1b[<r>;<c>R` on the input side.** Microsoft's own docs warn
   that failing to answer hangs the pseudoconsole. portable-pty sets it and answers nothing —
   *we* must answer it. (This alone is a strong argument for D3.)
3. **The real lever is not a flag, it's which ConPTY implementation is servicing you.** See D2b.

### D1 — Terminal emulation: `vt100`+`vte` vs `libghostty-vt` vs `alacritty_terminal`

| | version | published | build needs | Windows | maintenance |
|---|---|---|---|---|---|
| `vt100` | 0.16.2 | 2025-07-12 | cargo only | trivially (pure Rust) | **dormant 14 months**, 21 open PRs, 1 maintainer (410/415 commits) |
| `vte` | 0.15.0 | 2025-02-02 | cargo only | trivially | alive, low volume — **parser only, no screen** |
| `alacritty_terminal` | **0.26.0** | **2026-04-06** | cargo only | **shipped product target**, own ConPTY `tty` module | active, 2–3 releases/yr, changelog bolds breaking changes |
| `libghostty-vt` | 0.2.1 | 2026-07-18 | **Zig 0.16.x + git + network at build time** | CI green MSVC+GNU — **only on unreleased `master`** | active, 2 maintainers, API explicitly unstable, no 1.0 |

**vt100 is worse than the brief assumes, and I no longer recommend it.**

- The DECSTBM bug is real and confirmed: `grid.rs::scroll_up` gates on `!scroll_region_active()`,
  where `scroll_region_active()` is `scroll_top != 0 || scroll_bottom != rows-1`. **Any** non-full
  scroll region discards scrolled-off rows. There is an open one-line fix —
  [doy/vt100-rust#33](https://github.com/doy/vt100-rust/pull/33), opened 2026-07-10 with a
  regression test, independently reproduced — **still unmerged**. Nebula's vendored patch is that
  same fix, made by hand. The bug matters because it is exactly how Codex CLI commits history
  (`CSI 1;{top} r` + reverse-index).
- **There is no API to read scrollback rows.** You move the viewport with `Screen::set_scrollback(n)`.
  `scrollback_rows()` is itself an unmerged PR (#27) — nebula has it only because they added it to
  their vendored copy. **We could not implement our own `Screen` seam on published vt100 at all.**
- No reflow on resize (PR #38 closed unmerged), no OSC 8, no HVP (`CSI f` — a basic sequence,
  issue #26), incomplete mouse encodings (issue #17), and several open wide-char **panics**
  (issues #37, #28). Nebula already carries a `MIN_SIDE = 2` guard against one of those underflows.

So vt100 would mean forking on day one, and then owning every one of those fixes ourselves.

**libghostty-vt is the strongest emulator and the wrong foundation *right now*.** It is genuinely
Windows-CI'd (`.github/workflows/windows-ci.yml`, MSVC + GNU, static + dynamic, green runs through
Sept 2026) — better than I expected. But: `build.rs` requires **Zig 0.16.x on PATH** and by default
`git clone`s the pinned Ghostty source **during `cargo build`**; the Windows static-link fixes
(2026-08-29) land **after** the published 0.2.1, so working Windows needs a **git dependency on
`master`**, not the crates.io release; and the C header says verbatim *"not yet stable and is
definitely going to change."* Mitchell Hashimoto's Sept-2025 "~6 months to a tagged libghostty" has
slipped a year with no tag and no roadmap. This machine has no cargo, no rustc, no MSVC and no Zig.

**RECOMMENDATION: `alacritty_terminal` 0.26 for the screen model, behind our own `Screen` trait.**

- Pure Rust, no extra toolchain. Builds with cargo alone on MSVC and GNU.
- Handles top-anchored scroll regions correctly — no patch, no fork, no day-one debt.
- `Term<T: EventListener>` + `Grid` give a real scrollback (`Line(i32)`, negative = scrollback,
  which maps straight onto our seam), plus reflow on resize, selection, regex search over
  scrollback, damage tracking, OSC 8 hyperlinks and kitty-keyboard mode.
- Windows is a shipped Alacritty target, so it stays maintained. 0.26.0's only *Added* item is
  literally Windows shell argument escaping.
- Description is "Library for writing terminal emulators"; it keeps a **separate CHANGELOG whose
  header promises breaking changes are written in bold**. That is a weaker promise than semver but
  a real one.

Honest costs:
- 0.x with breaking changes every minor (0.25.0 renamed `Options::hold`; 0.26.0 changed
  `ChildEvent::Exited` to carry `ExitStatus`). Budget an afternoon per bump.
- **Zed — the largest external consumer — pins a *fork* by SHA** rather than tracking releases
  (`alacritty_terminal = { git = "…/zed-industries/alacritty", rev = "4c12966…" }`). That is the
  honest signal about reuse ergonomics, and we should assume we may end up doing the same.
- **No VT serializer.** vt100's `contents_formatted()` is the one thing it has that this doesn't.
  We need screen→VT bytes for persistence and restore-on-attach (D5, now R2), so we write our own
  ~200-line dumper over `Grid`. We own it; it is testable against M1.6's fixtures.
- Pins `windows-sys ^0.59` against a current 0.61 → a duplicate `windows-sys` in the tree. Cosmetic.

**Cost of being wrong:** if `alacritty_terminal`'s API churn or Alacritty-shaped ergonomics become
intolerable, the exits are (a) pin a fork like Zed does, or (b) swap to `libghostty-vt` behind the
`Screen` trait once it tags 1.0. Both are bounded **only if M1.6 (the conformance harness) exists
first** — so M1.6 is not optional. Choosing vt100 instead would have
meant forking immediately and inheriting a dead upstream; choosing libghostty-vt would have meant a
Zig toolchain and a network fetch in the build of the layer everything else sits on. Being wrong
about either of those is worse than being wrong about this.

### D2 — PTY backend

**RECOMMENDATION: `portable-pty = "0.9"` behind our own `Pty`/`SpawnSpec` seam, with
`alacritty_terminal::tty` as the named fallback (already in our tree via D1).**

Why portable-pty: it is the only crate presenting one API over unix `openpty` and Windows ConPTY
(8.5M recent downloads); its unix side already `setsid`s the child so `pgid == pid`; and its ConPTY
plumbing — proc-thread attributes, and crucially the **sideload preference** in D2b — is the best of
the three live options.

Honest costs, all verified:
- **Stalled.** 0.9.0 published 2025-02-11. Last *tagged* wezterm release 2024-02-03 — ~2.5 years.
  Wez Furlong's last commit to `pty/` was 2025-05-24; recent commits there are all outside
  contributors. Discussion #7675 (2026-03): ~18 months of unreviewed PRs, *"wez just isn't around at
  the moment"*, a community fork floated. **No official maintenance-mode statement exists** — this
  is circumstantial but strong. Note the monorepo source *is* moving (e.g. "Replace winapi with
  windows-sys", 2026-08-25) even though the crate isn't republished, so a git dependency is an
  option. A fork, `xpty` 0.3.6 (2026-03-17), exists; its flag handling is unverified.
- **It sets `INHERIT_CURSOR` and answers nothing** — see D0(2). We must answer the DSR-CPR or the
  pseudoconsole hangs. Our host-side screen (D3) answers it.
- **No Job Object.** `ProcThreadAttributeList::with_capacity(1)` carries only
  `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`. Adding `PROC_THREAD_ATTRIBUTE_JOB_LIST` — the only race-free
  way to have the child *born* inside a job — is a ~20-line change needing a fork.
- **`.cmd`/`.bat` resolution is its own code path, not std's.** `CreateProcessW` runs batch files via
  `cmd.exe`; std was hardened for this in 1.77.2 (CVE-2024-24576) but portable-pty doesn't use std.
  On Windows, npm-installed `claude` is `claude.cmd`. This hits us in week one.

Do **not** write a ConPTY wrapper from scratch. It is weeks of work to arrive at that file.

Note in passing: `alacritty_terminal`'s ConPTY passes **`flags = 0`**. Before D0 that looked like a
weakness; post-2024 it is arguably *more* correct than portable-pty's three flags, two of which are
no-ops and one of which imposes the CPR handshake. That is why it makes a credible fallback.

Ruled out: `conpty` (zhiburt) 0.7.0 — 2 years stale, Windows-only. `pty-process`, `rexpect`,
`ptyprocess` — unix-only (`rexpect` depends on `nix` ungated and won't even compile for Windows).
`tokio-pty-process`, `pty`, `winpty` — dead. `pty_rs` — does not exist.

### D2b — Ship the ConPTY redistributable

This is the highest-value Windows decision in the layer and it is not a flag.

`Microsoft.Windows.Console.ConPTY` on nuget.org (MIT, no dependencies, supports 10.0.17763.0+,
latest stable **1.24.260710001**, 2026-07-13) ships a matched **`conpty.dll` + `OpenConsole.exe`**
pair. `conpty.dll` looks for `OpenConsole.exe` beside the loading module (then an
architecture-infixed subdir), else falls back to the inbox conhost.

**RECOMMENDATION: ship the pinned pair beside our binary.**

- Both portable-pty and alacritty_terminal **already implement the sideload lookup**; neither
  **ships** the files. Wezterm-the-app bundles them; wezterm-the-crate does not. So we get the
  behaviour for free by dropping two files into the install layout.
- It decouples VT fidelity from the end user's OS build entirely — a 1.24/1.25 conpty is
  unconditionally post-#17510 passthrough. **I could not verify which inbox Windows build first
  carried post-#17510 ConPTY**; #17510 merged 2024-08-01, *after* 24H2/26100 forked, so "26100 has
  passthrough" is unconfirmed. Do not design around the inbox version.
- Pin the version and track it. Wezterm's issue #7774 exists precisely because a stale bundled pair
  (1.22.2502.04002) causes PowerShell to crash `0x80131623` on exiting TUI apps.

**Cost of being wrong:** ~4 MB of files in the install and a version to track. If we skip it, VT
fidelity silently varies by the user's Windows build and we will chase ghosts.

### D3 — Where the emulator runs: host-side, not client-side

Nebula puts the emulator in the **client**: the daemon keeps a 1 MB byte ring, the TUI holds a
`vt100::Parser` with 10 000 rows. We should do the opposite.

**RECOMMENDATION: the host process owns one authoritative `Screen` per live session, next to the
PTY, at the PTY's size.**

Three arguments, in order of force:

1. **ConPTY talks to us, and something must answer.** Even ignoring VT fidelity, a live ConPTY
   sends, at startup, `\x1b[c` (DA1), `\x1b[?1004h` (focus events) and `\x1b[?9001h`
   (win32-input-mode) — and, with `INHERIT_CURSOR`, a DSR-CPR that **blocks the pseudoconsole until
   answered**. Children add their own: `CSI 6 n` from crossterm's `cursor::position()`, which every
   inline-ratatui app calls at startup and which errors after a 2 s timeout. These must be answered
   *at the PTY*, not in a client that may not be attached. Answering them needs a screen.
2. **Byte logs are not faithful transcripts on Windows.** On unix a PTY is a dumb pipe and replay at
   the same size reproduces the screen. Under ConPTY, conhost mediates; across a resize, older bytes
   describe a geometry that no longer exists. The only place they can be interpreted correctly is
   next to the PTY, as they arrive.
3. **Everything nebula hand-built falls out for free.** Their daemon has no screen, so it grew a
   *second*, lazily-built vt100 parser purely to answer cursor reports (`pty/cursor.rs`), a 306-line
   hand-rolled CSI scanner for DA1/DSR/kitty (`pty/kitty.rs`), and OSC scanners for title
   (`pty/title.rs`) and progress (`pty/progress.rs`). Four hand-rolled byte scanners standing in for
   one screen.

Two more things it buys:
- **Attach becomes cheap.** "Current screen + N scrollback rows" instead of "replay up to 1 MB".
  Nebula measured that replay at 50–140 ms unoptimised / <15 ms optimised **per session switch** —
  which is why their `Cargo.toml` forces `opt-level = 3` on all dependencies in dev builds.
- **The SIGWINCH jiggle disappears.** Nebula resizes to `rows-1` and back on attach to force a
  repaint, at the cost of a visible redraw. With a restored screen it is unnecessary — and on
  Windows it would trigger a conhost reflow, which is worse.

**Cost of being wrong:** CPU and memory per *live* session with nobody attached. Mitigation is a
knob (smaller scrollback when unattached), not a redesign. If it ever dominates we could make the
screen lazy — but then the query answering breaks, and we are back where nebula is.

**Consequence for layer 3:** because ConPTY now negotiates win32-input-mode in-band, the host must
notice `CSI ? 9001 h` on the output stream and surface it, so the TUI encodes keys as
`CSI Vk;Sc;Uc;Kd;Cs;Rc _`. That is a `modes()` bit in the seam, not a flag at spawn.

### D4 — Who owns the process / how a session survives the UI closing

Options: (a) one long-lived **host** process owns every PTY, UI is a client (nebula's model);
(b) a **supervisor process per session**, so sessions survive the host dying or being upgraded;
(c) shell out to tmux/zellij — ruled out, not cross-platform.

**RECOMMENDATION: (a). One host owns every PTY. A session survives because the host survives.**

The reason is specifically Windows: an `HPCON` is owned by its creating process, there is no
documented way to hand it to an unrelated process, and `ClosePseudoConsole` must be called by the
owner. Option (b) would mean the supervisor holds the ConPTY and the host proxies every byte over a
second IPC hop — double the processes and double the IPC, for a failure mode we should make rare
instead. This is exactly where "easy on unix, hard on Windows" must lose.

Make host death survivable at the *data* level instead: snapshot each session's screen + scrollback
to disk periodically and on clean shutdown. A host crash loses the processes but not the history.

**Cost of being wrong:** if losing running agents on a host upgrade is intolerable, we need (b) —
which moves the PTY and the `Screen` into a separate binary and adds a transport. Large. Flagged as
**Open question 2**; settling it is what decides whether the restore series is ever picked up.

### D5 — Session state representation

**RECOMMENDATION: the `Screen` (grid + **line**-capped scrollback) is authoritative. A small byte
ring (~256 KB) is kept only as a short catch-up delta for a client that briefly lagged.**

- **Cap scrollback in lines, not bytes.** Nebula's ring is 1 MB of *bytes*, so how much history you
  keep swings wildly with how escape-heavy the app is — a chatty truecolor TUI burns it in seconds.
  Lines are what the user perceives.
- **Persistence is a screen dump, not a byte log.** `Screen::dump() -> Vec<u8>` (VT that reproduces
  the screen) plus metadata. Bounded, replay-cheap, and valid regardless of what ConPTY did to the
  geometry along the way. We write this dumper ourselves (see D1) — it is the one piece vt100 would
  have given us for free.

### D6 — Process-tree containment and termination

**RECOMMENDATION: Job Objects on Windows, `setsid` + process groups on unix. No machine-wide process
scans anywhere.**

- **Windows:** `CreateJobObject` + `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, one job per session.
  Closing the last handle (or `TerminateJobObject`) kills the child and every descendant in one
  kernel call. Race-free placement is `PROC_THREAD_ATTRIBUTE_JOB_LIST` at creation (needs the
  portable-pty fork from D2); the cheap first version is `AssignProcessToJobObject` immediately after
  spawn, with a small window in which the child could fork first. Start cheap, measure, fork if it
  bites.
- **Unix:** portable-pty already `setsid`s the child; `killpg` works.
- **Graceful termination is asymmetric and belongs in the seam, not at call sites.** There is no
  `SIGTERM` on Windows. The portable escalation is: write `0x03` into the PTY → wait →
  platform-forceful (`killpg(SIGHUP)` then `SIGKILL`; `TerminateJobObject`).
- `process-wrap` 10.0.0 (2026-08-24) does exactly this JobObject/ProcessGroup wrapping with tokio
  support — but it wraps `std`/`tokio` `Command`, and portable-pty spawns the child itself, so it
  **does not compose**. Read it for reference; write the ~150 lines per platform ourselves.

**Cost of being wrong:** a child setting `CREATE_BREAKAWAY_FROM_JOB` escapes; a host already inside
someone else's job (CI runner, some IDE terminals) can hit nesting limits. Both are rare and both
degrade to "an orphan survives", not data loss. `sysinfo` is the cross-platform fallback if we ever
need a tree walk — but it must not be load-bearing for correctness, which is nebula's mistake.

### D7 — Windows target and the role of WSL

**RECOMMENDATION: `x86_64-pc-windows-msvc` is primary. WSL cross-checks the unix path only, never
the Windows story.**

The machine has no `cargo`, no `rustc`, no MSVC toolchain — only `git` and a stopped Ubuntu WSL2.
MSVC is rustup's default Windows ABI and the one that coexists with the Node-based agent CLIs, so VS
Build Tools is a genuine M1.0 prerequisite. If Josh would rather run everything in WSL, that is a
*different and much cheaper project* — see **Open question 1**.

---

## Milestones

- **M1.0 — Toolchain and workspace skeleton.**
  rustup + VS Build Tools on Windows 11; the same workspace builds in WSL Ubuntu. `cargo test` green
  on both. A `wf-pty` crate containing nothing but the `Pty` trait.
  *~1 day. Depends on nothing. Real work: there is no Rust toolchain on the machine today.*

- **M1.1 — Spawn under a PTY, both platforms.** ✔ **DONE 2026-09-24**
  A `ptycat` binary: runs `cmd.exe` on Windows / `$SHELL` on unix under a PTY, pipes the child's
  bytes to stdout and terminal stdin to the child, forwards resize. Must answer ConPTY's startup
  DSR-CPR (D0(2)) — a minimal hard-coded reply is fine at this stage. Demonstrable: you can run
  `dir`, or `vim`, through it interactively.
  *~3 days. Depends on M1.0.*

  **Works, as built — and `ptycat` was never built.** The substance landed inside the daemon at
  M3.5 instead: `wf-daemon`'s `session.rs` spawns under `portable-pty`, writes, resizes, and feeds
  a `wf-screen` whose replies go straight back into the PTY. A standalone pipe-it-to-stdout binary
  would have been a second copy of that path, kept alive only to be demonstrated. So what was
  owed here was never the code; it was **the two verifications the entry asks for**, and they are
  what 2026-09-24 added.

  Both are read off a real child under a real pseudoconsole, because both are questions only the
  child can answer. `wf-probe` (`wf-daemon/src/bin/probe.rs`) is that child: `wf-probe size`
  prints its terminal's size whenever the platform says it changed, and `wf-probe cursor` writes
  the cursor query, reads whatever comes back on its own input, and prints it. `tests/terminal.rs`
  reads both off the screen.

  Decisions made while building:

  - **A probe rather than a shell one-liner.** `stty size` and `$Host.UI.RawUI.WindowSize` would
    almost do the first job, but nothing in PowerShell reads a raw escape reply off its own input
    without a fight, and two platform-specific one-liners buried in a test are two things nobody
    can debug. The probe asks the platform the way a real program does — `GetConsoleScreenBufferInfo`
    on Windows, `TIOCGWINSZ` on unix — and on Windows it must also set
    `ENABLE_VIRTUAL_TERMINAL_INPUT`, without which the console hands a child key events and the
    escape sequence being waited for never exists at all.
  - **The resize test starts at the spawn size**, so it cannot pass because the child was always
    100 columns wide, and it shrinks as well as grows: growing a pseudoconsole and shrinking one
    are not the same call underneath.
  - **Risk 5 is answered** — a resize does reach the child on Windows, through the console API,
    with no `SIGWINCH` and no re-notification needed.
  - **The cursor test fails loudly on silence.** `cursor none` is the interesting outcome: on
    Windows a child that is never answered produces no bytes at all, and without this test the
    symptom of losing that answer would be a pane that stays blank with nothing saying why.

  **Both platforms, watched.** Green on `windows-latest` and `ubuntu-latest` (push of
  2026-09-24), and green in the Ubuntu here once it had a toolchain: 417 tests, no failures. So a
  resize reaching the child and the cursor query being answered are both true on unix as well,
  which is the whole of what this entry was still owed.

  *Not done:* "answered on purpose" now means "a test fails if it stops". The answer still comes
  out of the emulator's own cursor position rather than the hard-coded reply the entry allowed,
  which is better than it asked for and worth keeping.

- **M1.2 — Windows PTY hardening.** ✔ **DONE 2026-09-24**
  Sideload the pinned `conpty.dll` + `OpenConsole.exe` pair (D2b) and verify it is being used, not
  the inbox one. Job Object containment (assign-after-spawn first). Graceful→forceful termination
  escalation. Exit-status normalisation. `.cmd`/`.bat` resolution — spawn `claude.cmd` correctly.
  Delete `PSEUDOCONSOLE_PASSTHROUGH_MODE` from anything we fork. Demonstrable: spawn a child that
  spawns grandchildren, kill the session, verify nothing survives — both platforms.
  *~1 week. Depends on M1.1. **Highest-risk milestone in the layer.** *

  **Works, as built:** ending a session ends everything it started. `tests/contain.rs` is the
  demonstration the entry asked for, three times over: a child that starts a grandchild which
  outlives it and ignores both the interrupt and the hangup, ended by hand, then by the daemon
  stopping, and then by a real daemon in a process of its own being killed outright with nothing it
  can run code after. The grandchild's process id is read back and watched until it is gone. The
  first two are one test on both platforms; the third is Windows only, because the guarantee is.

  Decisions made while building:

  - **A job object per session, assigned immediately after spawn** (`contain.rs`), with
    `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. The cheap version D6 said to start with; the race-free
    `PROC_THREAD_ATTRIBUTE_JOB_LIST` placement needs a fork of the PTY crate and buys only the
    microseconds between `CreateProcess` returning and the assign. The kill-on-close flag turned
    out to be the better half of the bargain anyway: a daemon that is killed outright takes its
    sessions' trees with it rather than orphaning them, which no amount of tidy shutdown code can
    promise.
  - **Unix is the process group**, which the PTY crate already gives us by `setsid`ing the child.
    `killpg`, no `ps`, no tree walk — the kernel knows.
  - **The escalation is interrupt → wait → hangup → wait → kill**, in `Session::stop`, and the
    hold is emptied whatever became of the child. That last part was not in the plan and is the
    part that matters: a polite exit does *not* take an agent's workers with it, and a backgrounded
    child is entitled to ignore the interrupt — which the test's grandchild does, deliberately. So
    the child we spawned gets its moment, and what it started is ended regardless.
  - **The sweep happens in the waiter thread, at the moment it reaps, and nowhere else.** This was
    wrong in the first cut and a review caught it. A process group is named by its leader's process
    id; a process id that has been waited for can be reissued, and the likeliest thing to be given
    it is another of our own sessions, which `setsid`s itself into a group of that number. So
    sweeping from `stop` — or, worse, from a `Drop` that can run minutes later because an attached
    client holds a reference — is a way to kill a stranger. The waiter has just reaped the child
    and is the one place where the group is certainly still its own. A hold refuses to fire twice
    for the same reason.
  - **Stopping waits for the tree to be quiet.** `TerminateJobObject` returns as soon as it has
    asked, and the processes die shortly after. That gap is the difference between putting a
    worktree away and being told its directory is in use, so `stop` waits for the job to empty
    before it returns. Unix needs no equivalent: nothing there holds a directory open against `rm`.
  - **A containment that could not be set up says so.** Both job-object calls are checked and a
    failure is one line in the log. A session with no job is a guarantee lost — the nested-job
    case in the risk table is a real way to get one — and it should be possible to find that out
    from the log rather than from a leaked process.
  - **`WORKFLOW_GRACE_MS`** sets how long that moment is, so a test about containment costs a
    second rather than several.
  - **A session we ended has no exit code.** The platform's number for a process it was told to
    terminate is an artefact of how it was killed — 137 from a job, 1 from a signal — and putting
    it on the pane invites the reader to look for meaning that is not there. A session that ended
    on its own still reports exactly what it exited with.
  - **The ConPTY pair is fetched, not shipped** (`scripts/fetch-conpty.ps1`), and the daemon
    says at startup which console is serving its PTYs. D2b asked for the pair to be shipped
    beside the binary; there is no install layout to ship it in yet, and inventing one to hold
    two files is the wrong order. The script puts the pinned pair where the loader looks, the
    log line makes the difference visible instead of silent, and the day there is an installer
    this becomes a line in it.
  - **"Verify it is being used" means asking the process, not the directory.** The first cut of
    that log line checked whether a file called `conpty.dll` sat beside the binary, which is a
    different question and the wrong one: the library can fail to load — wrong architecture, a
    blocked file, a missing export — and the PTY crate then falls back to the inbox console without
    a word, leaving the log confidently wrong about the one thing it exists to report. It now reads
    the loaded module list and prints the path the loader actually used. Watched in all three
    states: the pinned pair present and loaded, no pair at all, and a file of the right name that
    is not a library. Only the first names a path, which is what the milestone asked to have
    verified.
  - **What the sideload run taught.** The package spells the architecture two ways —
    `runtimes\win-x64\native` for the library, `build\native\runtimes\x64` for the host — so the
    pair is found by name and by an architecture segment rather than by a path anyone guessed. And
    a `.ps1` written in this repo's prose needs a byte-order mark: Windows PowerShell reads a
    BOM-less file as the ANSI codepage, which turns an em dash into three bytes, one of which is a
    double quote, which ends whatever string it was sitting in.
  - **`.cmd` resolution was already built**, at M4, and cost a live run to get right: resolving
    `claude` to `claude.cmd` is not enough, because `cmd` strips the outer quotes off the line it
    is given and the path breaks at its first space. The shim is read and the real `.exe` behind it
    is spawned, with no shell in the launch path at all. See M4.0 in 04-agents.md.
  - **Nothing is forked, so there is no `PSEUDOCONSOLE_PASSTHROUGH_MODE` to delete.** The flag is
    named in D0(2) and in no line of our code; the rule that matters is never to set bit `0x8`,
    which is now `GLYPH_WIDTH_GRAPHEMES`.

  *Not done:* only Windows has been watched **by a person**. The unix half is the same test and it
  is green on ubuntu-latest — pushed 2026-09-24, both jobs passing — so it has run, but nobody has
  sat in front of it. And the unix force leg is only reached because the test's grandchild traps
  the hangup; a real one that does not would die politely, so what is proven there is the group
  signal rather than the order of the escalation.

  **The assign-after-spawn window is narrower and is no longer silent** *(T16, 2026-09-25)*, **and
  it is not closed.** Said plainly because it would be easy to read this as a fix: the race-free
  placement is `PROC_THREAD_ATTRIBUTE_JOB_LIST`, the PTY crate does not expose it, and we are not
  forking the crate for it. What changed is that creating the job and setting its kill-on-close
  limit moved *ahead* of the spawn, so one call is left inside the window instead of three — two
  kernel calls out of it, on the order of microseconds against process startups of hundreds of
  milliseconds, which is the honest size of the win.

  **The part expected to actually pay is the reporting.** When a session's tree is reaped, one
  snapshot is walked from the child outwards and anything alive that is ours but not in the job is
  named in the log. Four decisions in that are worth keeping:
  - **A parent id alone is not evidence.** Windows never clears a dead parent's recorded id, so a
    long-lived process whose parent exited keeps pointing at that number — and the moment our
    child is given it, that stranger looks like our escapee. Measured during review: four of 474
    live processes on this machine pointed at a parent younger than themselves. Anything older
    than the child is refused.
  - **"Could not ask" is its own answer and gets its own line.** A process we may not open — an
    elevated installer, say — used to read as "fine". That is the single case most worth hearing
    about, because it is both the likeliest to escape and the likeliest to hold a checkout open.
  - **The walk is transitive**, because the classic leak is a shim: the child spawns `cmd /c ...`,
    the shim spawns the worker and exits, and the worker's recorded parent is a dead id. A chain
    whose middle has already gone cannot be reattributed by anybody, so what the log reports is a
    lower bound and says so.
  - **It is asked at the reap, not at the kill.** A session that ends on its own never goes through
    the stopping path, and after half an hour idle the handles are let go entirely — so asking
    there would have missed the overnight case, which is the one that produces the morning's
    undeletable worktree. The reap is also the last moment the child's id still means the child,
    which is what the whole parent match rests on.

  **What asking Windows costs, learned by making the suite slower.** The membership check first
  asked for the shim's child every 50ms, each ask a fresh PowerShell and a WMI query — which cannot
  make the answer come sooner and only queues process starts on the machine that is the reason it
  is late. Under load it took the whole `contain` target from seconds to a run that reached 91% of
  its own timeout. Asking every 500ms instead made the target *cheaper*, not dearer: 7–9 seconds
  down to 2.35 idle and 5.70 under sixteen saturating burners. The query also ran blocking on the
  test's own runtime, so the timeout around it could not fire while it ran — a hung query would
  have spent the whole budget and then reported itself as patience rather than as a hang.

  **A note for anyone reading those logs, learned by a test that flaked one run in six.** The
  first version of the escape test asserted a *count*, and intermittently saw three where it
  expected two. The third was a `conhost.exe` — a real child of the escaped shim, really running,
  really outside the job — which appears a few hundred milliseconds after the thing that starts it,
  so a single snapshot lands either side of the subtree finishing coming up. The detector was right
  every time and nothing innocent was ever accused; the test was wrong to pin the shape of a
  Windows process tree that is not ours to control, and it asserts membership now. **So a
  `cmd`-shaped escapee is reported together with its console host**, and that pair is one leak
  rather than two.

  *Not tested, and it cannot be:* neither the recycled-id refusal nor the unreadable case has a
  deterministic test — a pid cannot be forced to be reused, and an elevated process cannot be made
  the child of a test. What is tested is the machinery underneath and the walk itself, against a
  real escapee under a real shim. Unix has no window of this shape: a child is in its group from
  the moment it is forked, so the check is empty there and says why.

- **M1.3 — `Screen` trait + `alacritty_terminal` implementation.** ✔ **DONE 2026-09-25**
  *(the emulator at M3.5/M3.6; the dumper here)*
  *Bytes in, a `Grid` out, queries answered — see M3.5 in 03-tui.md. M3.6 added line-capped
  scrollback with absolute line numbers, counted across eviction, and reads of it by number.*

  **The dumper is built and has no caller.** Its only consumer is R2, which is parked, and Josh has
  already said restore is not needed for this version — so it was built knowing it would land dead.
  That was worth doing for one reason that was not the stated one: the round trip is a test of the
  **emulator**, which does have callers, and it found things nothing else had. A tab left in a cell
  is the emulator's own doing — it writes `\t` where the tab was pressed and then jumps to the next
  stop — so writing the cell back as a tab and carrying on shifted the rest of the row eight
  columns, which the `bash` fixture caught immediately.

  **What it is:** alternate screen if the grid is on one, each non-blank row painted with an
  explicit column per run, then the modes and the cursor. Round-tripped through all five recorded
  fixtures, cell for cell, and again a byte at a time.

  **The important part of the entry is what it does not carry**, because the contract is "replay
  reproduces the grid" and a silent gap in that is worse than a loud one. Two of them were found by
  review and are the ones that matter for R2, and **neither is fixable in the dumper**:
  - **Pending wrap.** A cursor parked past the last column after a full row replays without it, so
    the two grids compare **equal** and every test passes — and then the next byte the child writes
    lands in the wrong place. A shell that has just printed a full-width line is in that state
    constantly.
  - **The wrapped-line flag.** `Grid` has no equivalent of alacritty's `WRAPLINE`, so a restored
    pane reflows differently from the original the first time anybody resizes it, which is the
    thing R2 exists to do.

  Both are what `Grid` does not hold rather than what `dump` forgets, so closing them is a change
  to the wire type. Until then a dump is not enough for a restore that survives a resize, and the
  module says so in those words. The rest of the list — character set, application keypad, the
  kitty-keyboard flags, alternate scroll, underline style and colour, the pen after the last byte
  — is written down beside them.

  **One correction to this document's own ambition:** `ptycat --render` was never built and never
  will be; the substance is the daemon's session, as M1.1 already records.
  *As planned: feed bytes → grid + line-capped scrollback, cursor, modes, alt-screen, title, plus
  our own `dump()`, which `alacritty_terminal` does not provide. ~5 days estimated.*

*(M1.4 was here. Most of it exists — it was pulled forward at M3.5 — and what is left of it is in
**the restore series** below, with M1.7.)*

- **M1.5 — Detached host process + single-instance lock.**
  Spawn the host detached (unix `setsid`; Windows `DETACHED_PROCESS | CREATE_NO_WINDOW`, with no
  console window popping up), cross-platform advisory lock on a lockfile
  (`LockFileEx`/`flock`, `fs4`-shaped), stale-lock recovery, platform dirs via `directories`.
  Demonstrable: close the launching terminal — session still alive; a second launch finds the first
  rather than starting a rival.
  *~3 days. Depends on M1.2, M1.3 — it said M1.4, which has moved to the restore series. Overlaps
  L2's M2.1, which owns auto-spawn and the single-instance question from the other side; whichever
  is built first should be the one that keeps it.*

  ✔ **CLOSED 2026-09-30 — watched on Linux, and it found a hole.** M2.1 built all of this
  months ago; what was owed was the one line nobody had seen, and it is the kind of line only a
  Linux box can give you. **Everything the milestone asks for is now a watched thing rather than
  an asserted one.**

  **How the terminal was made to close for real**, because a shell exiting tidily proves nothing.
  A Python parent calls `pty.fork()`, which gives the child a new session with the pty slave as
  its **controlling terminal** — confirmed from inside the child: `tty=/dev/pts/0 pid=2096
  pgid=2096 sid=2096`. The parent then closes the master fd, which is mechanically what a terminal
  emulator does when its window closes: the kernel hangs the tty up, sends `SIGHUP` to the
  foreground group and the session leader, and revokes the controlling terminal for the whole
  session. `wf-tui` was `exec`'d so the app itself was the session leader.

  **The negative control is what makes it evidence.** Two `wf-daemon` processes were started in
  that session from the same binary with the same redirections, differing only in the
  `process_group(0)` that `launch.rs` passes. On the hangup — the session leader reaped with
  `signal = 1` — the plain one died with everything else and **the detached one did not**. Run
  twice, ten minutes apart, identical both times.

  **What the survivor was, read off it after the terminal was gone:** no controlling terminal
  (`tty_nr` 0), reparented to init, fds pointing only at `/dev/null`, the log, the lock, the
  listener and its own `ptmx`. A throwaway client linked against the repo's own `wf-core`
  handshook with it and got a `Snapshot` back with both entities — not "a socket file exists", a
  served snapshot. The `bash` it had started before the close was still running underneath it. So
  "session still alive" is true in both senses of the word.

  **The second half of the sentence, both ways.** A second `wf-daemon` by hand: exit 1, *already
  running on …*, the first untouched — and it is the `flock` that answers, the socket is never
  probed. Then the story that actually matters: with the survivor still up, `wf-tui` started in a
  **brand-new pty** connected to it (`ss -xp` shows the `ESTAB` into the live pid), spawned no
  rival, and drew the tree and the live shell. A session started in one terminal, surviving that
  terminal closing, picked up in another.

  **Stale-lock recovery, watched twice** — once by accident, on the negative control's leftover
  socket, and once on purpose with a `kill -9`. Both: `ConnectionRefused`, which is one of the two
  kinds `wf-tui` reads as "not running", then a fresh daemon that takes the lock, removes the file
  and binds a new socket. **The ordering in `transport/unix.rs` is why this is safe** — the lock
  is taken *before* the socket file is removed, so a loser can never delete a live daemon's socket.

  **Platform dirs agree with the crate we replaced.** `$XDG_RUNTIME_DIR/workflow/<instance>.sock`
  and `.lock` (WSL's trailing slash handled), falling back to a uid-checked `drwx------`
  `/tmp/workflow-<uid>/`; data in `~/.local/share/workflow/<instance>/`, honouring `XDG_DATA_HOME`.
  That is where `directories` would have put it, so `wf-core/src/dirs.rs`'s twenty hand-written
  lines are right on this platform.

  **The hole, and it is the reason this was worth doing — T38.** `transport/unix.rs` opens by
  saying the directory's mode is the boundary: `0700`, owned by us, checked rather than assumed.
  **That is true of the socket directory and only of the socket directory.** The data directory is
  `create_dir_all` with the ambient umask, so on a stock Ubuntu it and everything in it is `0755`
  / `0644` — including `agents/hooks-<id>.json`, which carries the agent's bearer token thirteen
  times over, and which `hooks/mod.rs` describes as *the* thing standing between another process
  and a session's status. On Linux any local user can read it out and post as that agent. Beside
  it, also world-readable: `state.json` and `daemon.log`. **This is Linux-only** — on Windows the
  tree is under `%LOCALAPPDATA%`, which carries a user-only inherited ACL — which is exactly why
  no amount of testing on the Windows desk could ever have found it.

  **Two watched differences, neither a defect.** The detach is `setpgid`, not the `setsid` this
  entry's wording says; it was watched sufficient, and the only residue is that the daemon keeps
  the dead session's sid, whose one reachable consequence is the orphaned-process-group rule if it
  were ever `SIGSTOP`ped — which it cannot be from a terminal it is not in the foreground of. And
  `Drop for Listener` removes the socket but not the lock beside it, so one empty file per instance
  accumulates in a tmpfs that clears at logout.

  ✔ **T38 FIXED 2026-09-30, and watched on the same box that found it.** `wf_core::dirs::private_dir`
  owns it now — and it is **the socket directory's own helper, lifted out of `transport/unix.rs`
  into `dirs` where the rest of the tree can reach it**, so there is one implementation of "a
  directory of ours" rather than a second pattern. The four writers that each made their own part
  of the tree route through it: `launch/mod.rs::log_at` (usually first on the machine, because the
  app starts the daemon), `store.rs::Json::write` (the path a hand-started daemon takes),
  `hooks::Settings::write`, and `trust::keep_a_copy`.

  **A directory already too open is narrowed; one owned by somebody else is refused** — the socket
  directory's two answers, for its reasons. Narrowing is not optional: `create_dir_all` never
  touches the mode of a directory that is already there, and every run before this one made it
  `0755`, so a fix that only created correctly would have done nothing on this machine or any
  other that had run the app. It walks back up to the root of our own tree and **no further** —
  `~/.local/share` is not ours to narrow, and there is a test saying so.

  **The token file gets a mode of its own; nothing else does.** `agents/hooks-<id>.json` is a
  credential rather than information and is handed to a child *by path*, so anything that comes to
  hold that path should find a file only this account can open. `0600` at creation, and set again
  while the file is still empty — because `mode` on an open applies only to a file that open
  *creates*, and the files already on disk are precisely the `0644` ones this is about. `state.json`
  and `daemon.log` get nothing: traversal needs `x` on the directory whatever the file says, so the
  `0700` is what actually stops another account, and a second mechanism to keep in step buys
  nothing.

  **Watched, on the Ubuntu, with the real `wf-daemon` binary** — the defect's exact starting
  position reproduced under the stock `umask 0022`, then the daemon run against it:

  ```
  before:  drwxr-xr-x  ~/.local/share/workflow  and  .../workflow/t38
  after:   drwx------  both
           drwxr-xr-x  ~/.local/share            <- untouched, as intended
           drwx------  /run/user/1001/workflow   <- socket dir, no regression
  ```

  *Left `0644` on purpose, inside a now-`0700` directory:* `state.json` and its two siblings,
  `daemon.log` and its `.old`, and any `hooks-<id>.json` an earlier run left for an id nothing
  reuses — whose token is dead the moment the daemon that minted it exits. Files are not swept
  because the directory is the boundary, and walking our tree chmodding files we did not
  necessarily write is more risk than it removes. `WORKFLOW_HOOK_LOG` is deliberately **not**
  routed through `private_dir`: its path comes from a developer's environment and may be anywhere,
  so privatising its parent would try to `chmod 0700` `/tmp` and then refuse to start.

  *Still unwatched:* refusing a directory owned by another user needs a second account; it is the
  socket directory's shipped code path, unmodified.

  *Still not covered:* **no agent has ever been launched on Linux at all** — trust, the worktree
  cut, the hook round trip and `--settings` merging have only run on Windows and on a runner, and
  the T38 reading above is of a file this machine has never produced from a live launch. No real
  terminal emulator has been closed on this app on Linux; the hangup here was a pty master closed
  by hand. Logging out, as opposed to closing a terminal, is a different question — systemd-logind's
  `KillUserProcesses` and a WSL distro shutdown will both take the daemon — and is untested. The
  1 MB log rotation has only ever run as a unit test there. And the T6 two-apps-in-one-instant
  collision was not exercised live, only the sequential case.

- **M1.6 — Conformance harness.** ✔ **DONE 2026-09-24**
  Recorded byte-log fixtures from real agent CLIs on *both* platforms (Claude Code, codex, plus
  `vim`/`htop` on unix and PowerShell on Windows), with golden screen renders. Must include the
  top-anchored-DECSTBM case explicitly, since that is the one that broke nebula and it is the
  regression test for any future emulator swap.
  *~4 days, then ongoing. Depends on M1.3. **Was "do not defer past M1.4"; read it now as: do not
  defer past the point where something depends on the emulator being right.** That point has
  passed — the pane, the scrollback and the progress scanner all rest on it, and there are no
  recorded fixtures behind any of them.*

  **Works, as built:** five recordings in `crates/wf-screen/tests/fixtures`, each with the screen
  it drew beside it, replayed by `tests/conform.rs`. Windows PowerShell and Claude Code through
  ConPTY; `vim`, `top` and `bash` on the Ubuntu. `fixtures/README.md` says where each came from
  and what it is for.

  Decisions made while building:

  - **The golden is more than the text.** It holds the size, the cursor, the modes, where the line
    numbering stands, the visible grid, the scrollback, **every run of non-default styling**, and
    what the screen wanted written back to the child. A text-only golden would pass a change that
    drew Claude Code's pane in the wrong colours, which is most of what that pane is.
  - **The size is in the file name** (`<what>.<cols>x<rows>.log`). A recording replayed at a size
    it was never made at is a golden of nothing in particular.
  - **Every recording is replayed again at one byte at a time, seven, and 997**, and must draw the
    identical screen. A sequence split across two reads from the PTY is the case a parser written
    as a search gets wrong, and it happens for real on every burst bigger than one read. This is
    the test that would catch a replacement emulator with a stateless parser.
  - **The scroll-region case is a rule, not a picture, so it is asserted rather than recorded.**
    Both halves of it: a region anchored at the top of the screen puts what leaves it into
    scrollback, and a region with a top margin does not, because nothing has left the screen. A
    golden would freeze one rendering of that; the assertions survive a change of emulator, which
    is the only moment either matters.
  - **The recorder is the daemon's own path** (`wf-daemon/examples/record.rs`): the same PTY
    crate, with a `Screen` answering the child while it runs, so what it captures is what a
    session would have seen. Without the answering, a Windows child never gets past its startup
    cursor query and the fixture is empty.
  - **One recorder, on both platforms** (Josh, 2026-09-24). The first cut had a second one in
    Python for the Ubuntu, which had no Rust toolchain; asked whether to keep it or install one,
    the answer was install. It was the right call twice over. The Linux fixtures are now the same
    animal as the Windows ones — `vim`'s queries are answered, and it sends a `DECRQM` in reply
    that the Python recorder never saw — and the suite runs there, which is how M1.1's unix half
    got looked at by a person rather than only by CI. The Ubuntu needed a C compiler as well as
    rustup; nothing links without one.
  - **The log ends where the watching ends.** A child we stop is sent a hangup, and a full-screen
    program answers one by leaving the alternate screen and saying so — `vim` prints "Caught
    deadly signal HUP" over the file it was showing, and the first Linux re-recording captured
    exactly that instead of the editor. That is our teardown in the fixture, not the program, so
    the log is taken before the kill. A child that left on its own is drained first instead,
    because none of what it said is ours.

  **What this settled, and it is the important part: `alacritty_terminal` 0.26 handles the
  scroll-region rule correctly, both halves of it.** The two plan documents disagreed — this one
  said "no patch, no fork, no day-one debt", and L3's M3.6 notes said alacritty loses those lines
  the way `vt100` does and passed that on as a warning to whoever built Layer 1. The warning was
  inherited from `vt100` and does not apply. See L3's M3.6/M3.7 entries, now corrected.

  **codex is deliberately not here** (Josh, 2026-09-24). It is the CLI whose inline viewport is the
  reason this case exists at all, and it is installed on neither machine. Asked whether to install
  it just to record it, the answer was no, and the reason is the right one: the rule it motivated
  is now asserted in both directions, which is stronger than one recording of it, and a recording
  would only age. If codex is ever actually used here, record it then — the recorder is one
  command.

  *Not done:* **htop** is not on the Ubuntu, so `top` covers that ground instead. There is no
  Linux recording of Claude Code, because the `claude` on that machine's `PATH` is the Windows one
  reached through `/mnt/c`.

  **~~And nothing runs the recorders on a schedule~~ — and still does not, on purpose** *(T19,
  2026-09-25)*. Three of the five fixtures produce a different result every time they are made, so
  a schedule would have traded a stale golden for a churning one. What was actually missing was
  smaller and more useful: **every recording now says what it is a picture of.** A sidecar per
  fixture with the program and its version, the machine, the date, the exact command, the sends in
  order, and one pasteable command line that reproduces it. Re-recording is a written procedure a
  person follows, and that is the whole of the automation.

  **The check is the part that makes it stick:** a recording without a sidecar fails the suite, by
  name, with the message saying what to write. That is a standing rule this milestone did not ask
  for and it binds whoever adds a sixth fixture — kept deliberately, because a set of recipes is
  worthless the moment one fixture arrives without one. The sidecar also carries the terminal size,
  which is the one field that can be *checked* rather than believed: it is in the file name too,
  and the two must agree.

  **What the recovery turned up about this entry's own claims.** Nearly everything was recoverable
  from the logs themselves — PowerShell's banner, `bash-5.2$`, Claude Code printing its own
  version, vim's keystrokes echoed in the ruler, top's one-second clock giving up its `-d 1`, and a
  471-byte file that is `seq 1 60` to the byte. Two things were not, and they are the correction:
  the claim above that "the Linux fixtures are now the same animal as the Windows ones" is **true
  of four of the five and not of `bash`**, whose log is byte-identical to the day it was first
  recorded, by a Python recorder that was deleted from the tree in the same commit that re-recorded
  the other two. So bash is the one fixture whose recorder no longer exists, and its sidecar says
  so. And two scratch files the recordings depended on are gone from `/tmp`; they are rebuilt in
  the README from the log bytes and labelled as reconstructions — one of which was initially
  rebuilt with a precomposed accent where the log has a combining one, which would have quietly
  dropped the very case that line exists to cover.

*(M1.7 was here; it is **R2** in the restore series below.)*

---

## The restore series — revisit later

M1.4 and M1.7 came out of the M1 line on 2026-09-23. They are kept together because they are one
question asked twice — **how exactly does a session come back?** — and because the answer to it is
currently "it does not have to": sessions survive the UI closing, not the daemon dying (the
overview, Josh's answer 2). Nothing on the critical path waits on either.

They are a series rather than a cut. The moment that answer changes — a daemon you can restart
without losing every pane, or an upgrade that does not cost you four running agents — both come
back, in this order, and the work is real.

- **R1 — `Session` as one object, and reattach fidelity.** *(was M1.4)*
  Spawn, write, resize, subscribe, snapshot, terminate; host-side query answering (DSR/CPR/DA1) off
  the screen; detect and surface `CSI ? 9001 h`.
  **Most of this is built already** and was never a Layer 1 milestone in practice: `wf-daemon`'s
  `session.rs` spawns, writes, resizes, subscribes and terminates, `wf-screen` answers the queries
  host-side (M3.5), and a second client reattaching to a live session with its screen and scrollback
  intact is a test that passes today (M3.5, M3.6). What is genuinely left is the `CSI ? 9001 h`
  detection, and the reattach guarantee holding across a *daemon* restart rather than a client one —
  which is the part that depends on the answer above.
  *Was ~1 week; what remains is a day or two, plus whatever R2 asks for.*

- **R2 — Snapshot persistence.** *(was M1.7, already marked cuttable there)*
  Periodic and on-shutdown `Screen::dump()` + metadata to the data dir; restore on daemon start.
  Restores the transcript, not the processes. Needs the grid→VT dumper that M1.3 still owes — the
  emulator has no serializer of its own (L1 D1), which is the one real cost in here.
  *~3 days, plus the dumper.*

**What would bring them back:** any of — the daemon needing to be restartable in place; wanting a
pane to survive a `cargo build` of the daemon itself; or a session count where losing them all to a
restart stops being an inconvenience and starts being a reason not to restart.

---

## Seams exposed upward

Four types. Nothing here is `Serialize` — layer 2 defines its wire types and converts.

```rust
// ---- wf-pty ----------------------------------------------------------------

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub struct PtySize { pub cols: u16, pub rows: u16 }

pub struct SpawnSpec {
    pub program:   OsString,
    pub args:      Vec<OsString>,
    pub cwd:       PathBuf,
    pub env_set:   Vec<(OsString, OsString)>,
    pub env_unset: Vec<OsString>,
    pub size:      PtySize,
}

#[derive(Copy, Clone, Debug)]
pub enum Exit { Code(i32), Signal(i32), Unknown }

// ---- wf-session ------------------------------------------------------------

pub type Seq = u64;

pub struct Session { /* opaque: owns pty, child, job/pgroup, screen */ }

impl Session {
    pub fn spawn(spec: SpawnSpec) -> io::Result<Arc<Session>>;

    pub fn write(&self, bytes: &[u8]) -> io::Result<()>;
    pub fn resize(&self, size: PtySize) -> io::Result<()>;
    pub fn terminate(&self, grace: Duration);      // graceful -> forceful, whole tree

    pub fn state(&self) -> SessionState;           // Running { pid } | Exited { exit }
    pub fn subscribe(&self) -> broadcast::Receiver<SessionEvent>;

    /// Borrow the authoritative screen. Layers 2/3 read it; nobody else feeds it.
    pub fn screen(&self) -> impl Deref<Target = dyn Screen> + '_;

    /// Recent raw output for a client that briefly lagged. `None` if `from`
    /// fell off the ring — the caller must then re-read `screen()`.
    pub fn delta_since(&self, from: Seq) -> Option<(Seq, Bytes)>;
}

#[derive(Clone, Debug)]
pub enum SessionEvent {
    Output { seq: Seq, data: Bytes },   // raw bytes, already applied to the screen
    Screen,                             // screen changed; re-read it
    Exited { exit: Exit },
}

// ---- wf-vt -----------------------------------------------------------------

pub trait Screen: Send {
    fn feed(&mut self, bytes: &[u8]);
    fn resize(&mut self, size: PtySize);
    fn size(&self) -> PtySize;

    fn cursor(&self) -> (u16, u16, bool);          // col, row, visible
    fn alt_screen(&self) -> bool;
    fn modes(&self) -> Modes;   // bracketed paste, mouse, app cursor/keypad, win32-input (9001)
    fn title(&self) -> Option<&str>;

    fn scrollback_rows(&self) -> usize;
    /// `idx >= 0` = visible row; `idx < 0` = scrollback, -1 nearest.
    fn row(&self, idx: i64) -> Option<RowRef<'_>>;

    /// VT bytes that reproduce this screen. Ours, not the emulator's.
    fn dump(&self) -> Vec<u8>;
}
```

**Deliberately NOT in the seam:**

- **No registry, no session map, no ids.** `Session::spawn` returns an `Arc<Session>`; layer 2 decides
  what a `SessionId` is and keeps the table. Layer 1 stores nothing globally.
- **No serialization, no IPC, no protocol.** Nothing derives `Serialize`. The wire format is layer 2's.
- **No input encoding.** Key events → bytes is layer 3. Layer 1 takes bytes on `write()`.
  win32-input-mode and kitty flags are *reported* via `modes()`; encoding against them is the TUI's job.
- **No terminal-query answering surface.** DA1/DSR/CPR/XTVERSION are answered **internally** off the
  screen. Nothing above should know it happens. (This is the single biggest simplification vs nebula.)
- **No agent knowledge.** No busy/idle, no "is this Claude", no session-id scraping, no hooks.
  `title()` is in because it is plain OSC 0/2 screen state; interpreting it is layer 4.
- **No rendering, selection, search or clipboard.** `row()` lends cells; the TUI draws. (Note:
  `alacritty_terminal` *has* selection and search — we deliberately don't re-export them, so that
  swapping the emulator stays possible.)
- **No git, no config, no path policy.** Layer 1 takes a `cwd` and an env list and asks no questions.
- **No daemonisation policy.** M1.5 provides `spawn_detached()` and a lock primitive; *when* to spawn
  a host and how clients find it is layer 2.
- **No concrete `Cell` type beyond a minimal attribute set** (text, fg, bg, bold, italic, underline,
  inverse). Anything richer nails us to one emulator.

---

## Cross-platform risks

| # | Risk | Windows | Unix | Fallback |
|---|---|---|---|---|
| 1 | **`INHERIT_CURSOR` blocks the pseudoconsole** until the startup DSR-CPR is answered. portable-pty sets it and answers nothing. | **Real, blocks M1.1** | N/A | Answer it (host-side screen, D3). Or fork to drop `0x1`. |
| 2 | **Bit `0x8` is now `GLYPH_WIDTH_GRAPHEMES`, not `PASSTHROUGH_MODE`.** Setting it silently changes text measurement, no error. | Real footgun | N/A | Never set it. Delete the constant in any fork. |
| 3 | **VT fidelity depends on which ConPTY services you**, and I could not confirm which inbox build first shipped post-#17510 passthrough. | Real, unquantified | N/A | D2b: ship the pinned NuGet `conpty.dll`+`OpenConsole.exe` pair. |
| 4 | **ConPTY mediates the stream**, so byte logs are not faithful transcripts across a resize. | Real | N/A | D3: host-side screen is authoritative; never replay old bytes across a geometry change. |
| 5 | **No `SIGWINCH`.** Resize is `ResizePseudoConsole`; the child learns via the console API. Node reads `process.stdout.columns`. | **Verified 2026-09-24 (M1.1)**: a resize reaches the child, growing and shrinking | Fine | Was "verify in M1.1"; `wf-daemon/tests/terminal.rs` is that verification. No re-notification needed. |
| 6 | **No signals.** | Write `0x03` into the PTY, then `TerminateJobObject`. `GenerateConsoleCtrlEvent` needs console attachment and is unusable from a detached host. | `killpg` | — |
| 7 | **Orphan containment.** | Job Object; `CREATE_BREAKAWAY_FROM_JOB` children escape; nesting limits if already inside someone's job | `setsid` + `killpg` | Accept the rare orphan. Do **not** build a `ps`-scan fallback. |
| 8 | **`.cmd`/`.bat` shims.** npm installs `claude` as `claude.cmd`; portable-pty does its own quoting, not std's hardened path (CVE-2024-24576). | Real, week one | N/A | **Done, better than this said (M4.0):** read the shim, spawn the real `.exe` it names. No `cmd`, no quoting, no shell in the launch path. |
| 9 | **Encoding.** ConPTY speaks UTF-8 VT, but a legacy child can emit the OEM codepage. | Possible | N/A | Lossy-decode at the emulator; assume nothing in layer 1 is valid UTF-8. |
| 10 | **Single-instance lock.** `flock` doesn't exist. | `LockFileEx` | `flock` | One cross-platform helper. Nebula's `extern "C" fn flock` is a dead end. |
| 11 | **Detaching the host** without popping a console window. | `DETACHED_PROCESS \| CREATE_NO_WINDOW` | `setsid` | Verify "close the launching terminal, session lives" explicitly in M1.5. |
| 12 | **Runtime/data dirs.** `$XDG_RUNTIME_DIR` at mode `0700` has no Windows equivalent. | `%LOCALAPPDATA%`, ACLs not chmod | XDG | `directories` crate. The 0700 *security* property is layer 2's IPC-auth problem — flag it there. |
| 13 | **IPC transport (layer 2, but it constrains us).** Rust std does not surface AF_UNIX on Windows; `tokio::net::UnixStream` is `cfg(unix)`. | Named pipes | Unix socket | Not our layer — but nothing in layer 1 may assume an fd. |
| 14 | **WSL is not a Windows test.** `cargo test` in WSL exercises only the unix path. | — | — | CI must run native Windows, or every risk above hides. |
| 15 | **portable-pty is stalled** (0.9.0, Feb 2025; ~18 months of unreviewed PRs). | Both | Both | Fork `pty/` (~3k lines, MIT) — which we likely do anyway for the job list — or switch to `alacritty_terminal::tty`, already in the tree. |
| 16 | **`alacritty_terminal` breaks API every minor**, and its largest consumer (Zed) pins a fork by SHA. | Both | Both | Budget an afternoon per bump; pin a fork if it gets bad. M1.6 is the safety net. |

---

## What nebula does here that we should consider NOT doing

1. **Don't put the emulator only in the client.** It forces you to hand-build everything a screen
   would have given you: a second shadow vt100 parser just for cursor reports (`pty/cursor.rs`), a
   306-line CSI scanner for DA1/DSR/kitty (`pty/kitty.rs`), an OSC scanner for the title
   (`pty/title.rs`), another for progress (`pty/progress.rs`). Four hand-rolled byte scanners
   standing in for one screen — and on Windows you'd need a fifth to answer ConPTY's own startup
   handshake. (D3.)
2. **Don't do `ps`-based process discovery.** `ps -axo pid=,ppid=,pgid=,stat=` parsed into a tree
   before every kill, plus a `detached_job_under()` heuristic that treats a failed `ps` as "busy".
   Unix-only, machine-wide scan for a per-session question. Job objects and process groups answer it
   directly. Delete the idea.
3. **Don't use `vt100` at all, and don't vendor-and-`[patch.crates-io]` anything.** Nebula vendors the
   whole crate for a 15-line fix — which turns out to be the *same* fix as an upstream PR that has sat
   unmerged since July 2026. That is the maintenance reality of vt100: you fork, and then you own
   scrollback reads, reflow, `CSI f`, mouse encodings and several open panics. Separately,
   `[patch.crates-io]` on a foundation crate rewrites the graph for every consumer and every tool.
4. **Don't force `opt-level = 3` on all dependencies in dev builds to make attach fast.** That is a
   symptom. The cause is replaying up to 1 MB of bytes through a parser on every session switch; the
   cure is D3 + D5, not the profile.
5. **Don't do the SIGWINCH "jiggle".** Resizing to `rows-1` and back to force a repaint costs a
   visible redraw on every attach — and on Windows would trigger a conhost reflow.
6. **Don't cap scrollback in bytes.** 1 MB of bytes is an unpredictable number of lines. Cap lines.
7. **Don't hand-write terminal-query answering.** Once the screen is host-side, DSR/CPR/DA1 are reads.
   Keep it internal — it is not a seam.
8. **Don't build agent-specific output scanners into the PTY layer.** `pty/cloud.rs` scrapes a Claude
   Cloud session id from the byte stream, with an `arm_cloud_scan()` that re-scans history. If layer 4
   wants that it can subscribe to `SessionEvent::Output`. It does not belong under the PTY.
9. **Don't over-tune output coalescing here.** Nebula's 5 ms hold anchored to the last flush is well
   reasoned and we will land somewhere similar — but it should come from measurement against real
   sessions, not be copied as a constant.
10. **Don't let the client hold 10 000 rows × cols per attached session and then invent a memory
    budget to claw it back** (`estimated_cells`, `drop_history`). One host-side screen per session
    with a line cap is bounded by construction.

---

## Open questions for Josh

1. **Is native Windows the target, or is WSL an acceptable Windows story?**
   The biggest fork in the plan. If WSL is acceptable, D2/D2b/D6 and most of the risk table
   evaporate, M1.2 disappears, and this becomes nebula's problem shape at maybe 40% of the cost —
   but you lose Windows-native agent CLIs, Windows paths and Windows-hosted worktrees. If native
   Windows is the point, M1.2 decides whether the project is viable and should be attacked early.
   **Everything above assumes native Windows.**

   **Answered by M1.2 (2026-09-24): native Windows, and it is viable.** What this question was
   really about — whether a session's processes can be ended on Windows the way `killpg` ends them
   on unix — is a job object per session, about sixty lines, and it is tested. The rest of the
   Windows story was found and paid for on the way: the startup handshake at M3.5, the launcher
   trap at M4.0, the pipe's access list there too, and who is answering on it at M2.6. WSL was
   never taken.

2. **Must sessions survive the *host* dying or being upgraded, or only the UI closing?**
   "Only the UI" → D4 as written, simple. "Also the host" → per-session supervisor processes, which
   on Windows means an extra IPC hop because `HPCON` can't be handed over. Roughly doubles this
   layer. **Answered "only the UI"** (overview, 2026-09-23), which is why M1.4 and M1.7 are now the
   restore series rather than milestones.

3. **How many concurrent live sessions should this comfortably hold?**
   3–5, or 20+? A host-side emulator per live session (D3) is obviously right at 5 and worth
   measuring at 20. Decides whether sessions need an idle strategy — L2's M2.6 owns the reaping.

4. **Can two clients attach to one session at once?**
   If yes: whose size wins on resize, and does one client's scroll affect the other? Small if decided
   now, an awkward retrofit later.

5. **Minimum Windows version, and are we willing to ship ~4 MB of Microsoft-redistributed ConPTY
   beside the binary?** (D2b.)

   **Answered by M1.2 (2026-09-24): willing, but not yet shipping.** There is no install layout to
   put them in, so a script fetches the pinned pair into the build directory and the daemon says at
   startup which console actually answered. The day there is an installer, the two files are a line
   in it. The minimum Windows version is still unstated. Saying no means VT fidelity varies silently with the user's OS build.

6. **Does anything other than agent CLIs need to run in a pane?**
   If it's only Claude Code / codex / cursor (VT-speaking Node apps), the emulator feature bar is low.
   If plain shells, `vim`, `htop`, mouse and full-screen apps are first-class, the bar rises — and the
   libghostty-vt question gets sharper sooner.
