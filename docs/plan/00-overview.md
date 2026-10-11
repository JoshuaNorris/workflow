# Plan overview — reconciled

Four layer plans were written in parallel on 2026-09-21 by agents that could not see each
other's work. This document reconciles them: what is settled, where they disagreed, what the
critical path is, and what is still blocked on Josh.

Read this first. The layer docs are the detail:

| | Layer | Doc | Lines |
|---|---|---|---|
| 1 | Foundation — PTY, emulation, supervision | [01-foundation.md](01-foundation.md) | 549 |
| 2 | Daemon & state — IPC, store, git | [02-daemon.md](02-daemon.md) | 789 |
| 3 | TUI — ratatui app, tree, panes, input | [03-tui.md](03-tui.md) | 892 |
| 4 | Agent integration — harnesses, status, worktrees | [04-agents.md](04-agents.md) | 495 |

---

## ~~► TASK 1 — install the Rust toolchain~~ — **DONE 2026-09-21**

Was: nothing else can start until this is done — `M*.0` in three of the four layer plans.

Installed and verified end to end on 2026-09-21:

| | |
|---|---|
| VS Build Tools 2022 | 17.14.41, `Microsoft.VisualStudio.Workload.VCTools` + `--includeRecommended` |
| MSVC toolset | 14.44.35207 — `link.exe` present under `bin\Hostx64\x64` |
| Windows SDK | 10.0.26100.0 |
| rustup / cargo / rustc | cargo 1.98.1, rustc 1.98.1 (48a229cea 2026-09-01) — past ratatui 0.30's 1.88 MSRV |
| Default host target | `x86_64-pc-windows-msvc`, the only installed target |
| Link check | `cargo new` → `cargo run --release` → `Hello, world!`, exit 0 |
| git | 2.53.0 — was already present |

Install was `winget install Microsoft.VisualStudio.2022.BuildTools` with
`--override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`,
then `rustup-init.exe -y --default-toolchain stable --profile default --no-modify-path`.

`--no-modify-path` was deliberate — rustup-init probes for the MSVC toolchain and can drop into
an interactive prompt, which hangs a non-interactive shell. **`%USERPROFILE%\.cargo\bin` was
therefore appended to the user `Path` by hand**, written as `ExpandString` to match the
`%USERPROFILE%\go\bin` entry already there. Shells open at that moment did not see it.

> ### Correction — MSVC does not live where this doc said to look
>
> The pre-install table claimed "MSVC **absent** — `C:\Program Files\Microsoft Visual Studio\2022`
> exists but is empty." The directory is real and it is empty, but **that is not where Build Tools
> 2022 installs.** It went to:
>
> ```
> C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools
> ```
>
> The 2022 installer is still x86-rooted, so the `Program Files` path stays empty forever and
> testing it will report "no compiler" on a machine that has one.
>
> **Detect the toolchain with `vswhere`, never with a path test:**
>
> ```
> C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe ^
>   -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 ^
>   -property installationPath
> ```
>
> `vswhere.exe` itself is always at that fixed `Program Files (x86)\...\Installer\` path — that is
> the one path Microsoft documents as stable. Note it appears as soon as the bootstrapper
> registers the instance, i.e. **`vswhere` returns an `installationPath` while the install is
> still running and the directory is still empty** — presence of the path is not proof the
> compiler is there. Check for `link.exe` under `VC\Tools\MSVC\*\bin\Hostx64\x64\` if that
> distinction matters. This applies to CI as much as to this machine.

Next: **M3.0** — half a day, no dependencies, and the first milestone that puts something on
screen. Do it before the deeper foundation work, for morale and to prove the toolchain through a
real dependency tree rather than a hello-world.

---

## Premises from the brief that turned out to be wrong

Both were mine, and both were corrected by agents reading primary sources. Recorded here so
nobody re-derives them.

**1. "portable-pty doesn't pass the modern ConPTY flags."** False. It passes
`INHERIT_CURSOR | RESIZE_QUIRK | WIN32_INPUT_MODE` (read directly from
`wezterm/wezterm:pty/src/win/pseudocon.rs`), and the flag values in the brief were transposed.
More to the point, **Microsoft deleted all three flags in 2024** — PR microsoft/terminal#17510
removed `VtEngine`, making passthrough unconditional at roughly 20× throughput, and
`WIN32_INPUT_MODE` is now negotiated in-band via `CSI ? 9001 h`. The flags are harmless no-ops.

> **Live footgun:** bit `0x8` was reassigned to `PSEUDOCONSOLE_GLYPH_WIDTH_GRAPHEMES`, and
> portable-pty still carries a dead `PSEUDOCONSOLE_PASSTHROUGH_MODE = 0x8` constant. Enabling
> it to "modernise" the code silently changes text measurement, with no error.

**2. "The emulator choice is vt100+vte versus libghostty-vt."** Both rejected — see below.

---

## Settled

### Terminal emulation — `alacritty_terminal` 0.26 *(Layer 1 D1)*

Neither option in the brief survives contact:

- **`vt100`** is dormant 14 months with 21 open PRs and a single maintainer, and — decisively —
  **published `vt100` has no API to read scrollback rows at all.** `scrollback_rows()` is itself
  an unmerged PR; nebula only has it because they added it. We could not implement the `Screen`
  seam on it. The DECSTBM fix nebula vendored is also still an open upstream PR (#33).
- **`libghostty-vt`** is the best emulator and the wrong foundation *now*: its `build.rs` needs
  **Zig 0.16.x on PATH and git-clones Ghostty during `cargo build`**, Windows static-link fixes
  land after published 0.2.1, and its own C header says the API "is definitely going to change."
  Its Windows CI is genuinely green, which was better than expected. Revisit when it stabilises.
- **`alacritty_terminal` 0.26.0** is pure Rust, ships Windows as a target, and handles
  top-anchored scroll regions correctly out of the box — the exact bug nebula hand-patched.
  Real scrollback (`Line(i32)`, negative = history), reflow, OSC 8, kitty keyboard.
  Costs: 0.x breaks on every minor, no VT serializer (we write ~200 lines of grid→VT dump for
  persistence), and Zed pins a fork by SHA rather than tracking releases.

### The emulator runs where the PTY is — not in the client *(Layer 1 D3, resolves Layer 3's fork)*

Layer 3 raised client-side vs daemon-side as a cross-layer fork it couldn't settle alone.
Layer 1 settles it: **daemon-side.** Nebula splits bytes (daemon) from parser (client), and that
split forced four hand-rolled byte scanners — a second shadow vt100 parser for cursor reports, a
306-line CSI scanner, OSC title, OSC progress. On Windows we'd need a fifth just to answer
ConPTY's own startup handshake. Host-side emulation makes DSR/CPR/DA1 free, makes attach cheap,
and deletes the SIGWINCH-jiggle hack.

Consequence for Layer 2's protocol: the wire carries **screen snapshots and deltas, not raw bytes.**

### IPC — named pipe + unix socket on tokio's own primitives *(Layer 2 D1, revised)*

Still tokio, but **the original reason was wrong and has been retracted.** The first version of
this plan said `interprocess` cannot set a Windows named-pipe DACL. It can, and more safely than
tokio: `os::windows::local_socket::ListenerOptionsExt::security_descriptor()` fed by
`SecurityDescriptor::deserialize(sddl)` is a safe path, where tokio's only route is
`unsafe create_with_security_attributes_raw` plus hand-rolled
`ConvertStringSecurityDescriptorToSecurityDescriptorW`/`LocalFree`.

The honest reasons to still pick tokio: its "uniform API" benefit is largely illusory (cfg-gated
single-variant enums, two different sealed traits for access control), it buys nothing on the unix
half (it wraps tokio's UDS, and its `mode()` doesn't work on macOS anyway), and it is
single-maintainer with a "passive" badge — where open issue #95 is a *failing test on the
security-descriptor path itself*. The choice is also deferrable: `interprocess` can be taken as an
SDDL helper only, while keeping tokio's transport.

> **Security — must fix, not optional.** A Windows named pipe with the default security
> descriptor grants **read access to Everyone** (verified verbatim from Microsoft's docs). On our
> protocol that is every byte of every agent's terminal output. Fix is SDDL, about half a day.
> The same doc warns that granting `FILE_GENERIC_WRITE` implies `FILE_CREATE_PIPE_INSTANCE` — a
> write grant lets a client hijack the pipe name.
>
> **Scope caveat, marked as inference:** that another standard user cannot obtain a *write* handle
> follows from the access-rights table but is never stated outright by Microsoft. Treat the read
> exposure as confirmed and the write protection as unverified.

### Status detection — Claude Code's HTTP hooks, not screen-scraping *(Layer 4 D1)*

Verified live against Claude Code 2.1.278: `"type": "http"` hooks work. A local listener received
POSTs for `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Stop` and `SessionEnd`, with our
`Authorization: Bearer` header honoured. This deletes nebula's entire hook-installation problem —
no script on disk, no shell, no Windows `.ps1`/`.sh` fork, no env-var guard. Nebula's
`installer.rs` is 1,024 lines; ours should be under 100.

Also verified: **`--settings` hooks merge with the user's own** (our Stop hook fired *and* Josh's
`archive-flush.ps1` ran), so we use a per-session `--settings` file and never write to a file Josh
owns. And **`--session-id <uuid>` works**, so we mint the id before launch and skip nebula's
session-id discovery dance.

`SessionStart` rejects HTTP hooks. We don't need it.

### App architecture — `view` takes `&Model`, never `&mut` *(Layer 3 D2)*

The diagnosis of nebula's 8,085-line `ui.rs`: its signature is `draw(f, app: &mut App)`, so the
draw pass is also where hit-testing, scroll clamping and cursor placement get written back.
Model/Msg/update/view with a plain `Vec<Effect>`, no framework; `view` returns a `LayoutReport`
the loop applies afterwards. Plus overlays as trait objects in their own files (nebula has two
parallel 17-arm matches over its `Overlay` enum), a 500-line-per-file CI check, and tests out of
the module — 34,600 of `event_loop.rs`'s 35,398 lines are inline tests.

### Smaller settled calls

| Decision | Choice | Source |
|---|---|---|
| Pane widget | Write our own (~180 lines), not `tui-term` | L3 D3 |
| Wire protocol | `[u32 LE len][payload]`, MessagePack, `WORKFLOW_WIRE=json` toggle | L2 D2 |
| Persistence | Plain JSON, atomic rewrite, debounced, behind a `Store` trait — not SQLite | L2 D3 |
| Single-instance | The listener *is* the lock; no separate lockfile dance | L2 D4 |
| Git | Shell out to `git`, not `gix`/`git2` | L2 D5 |
| Hook callback | Agent hooks hit our own CLI over the same pipe — no second HTTP listener | L2 D6 |
| Process containment | Job Objects + `KILL_ON_JOB_CLOSE`; delete nebula's `ps`-sweep | L1 D6 |
| Key events | Filter to `Press` — Windows emits `Release` unconditionally | L3 |

`tui-term` is documented as a genuine fallback, not a dead end — the Layer 3 agent corrected
itself on this: it *is* maintained (0.3.4, 2026-09-01) and is *not* hard-wired to vt100. The
reasons to write our own are narrower — no width/continuation API, and it bakes the scroll offset
into screen coordinates.

### Library facts worth not re-deriving

Verified against primary sources; several contradict the obvious assumption.

- **`rmp-serde` encodes enum variants by NAME, not index** — read from its source; its own docs say
  the opposite and upstream issue #327 admits the doc bug. Inserting or reordering protocol
  variants is therefore safe, which for a protocol that will churn weekly is the whole argument
  for it.
- **`bincode` is disqualified outright** — RUSTSEC-2025-0141, unmaintained, no patched version.
  `ciborium` is dormant (no release since Jan 2024).
- **`git2` 0.21.0 *does* have full worktree CRUD** (`Repository::worktree()` wrapping
  `git_worktree_add`). The case against it is cost, not capability — a `cc` build of libgit2 plus
  unconditional `libz-sys` for a verb we get free from a subprocess we already require.
  **`gix` genuinely cannot create worktrees** (confirmed four ways, including an open WIP PR by the
  maintainer with `[ ] create` unticked).
- **`first_pipe_instance` is self-cleaning** — instances vanish when the last handle closes,
  including on process death. No stale artifact, unlike a unix socket. Windows' single-instance
  story is *better* than unix's here, not worse.
- **`DETACHED_PROCESS` alone** gives both no-window and survives-terminal-close;
  `CREATE_NO_WINDOW` is documented as ignored alongside it. The usual both-flags incantation is
  cargo cult.
- **macOS cannot reliably `chmod` a unix socket**, so the `0700` parent directory is the entire
  access-control story there. Linux abstract-namespace sockets have no permissions at all.
- **AF_UNIX on Windows is dead for tokio** — issue #2201 is "no plans", and the mio and std PRs
  both closed unmerged. Named pipes are not a preference.
- **Loopback TCP is not a shortcut** — Rust's std cannot set a Windows file ACL at all, and
  peer-PID is unusable for authorization on all three platforms.
- **`redb` 4.3.0 is the escape hatch if JSON stops scaling**, not SQLite — pure Rust, stable file
  format, Windows in CI, 4 open issues. `sled` and `fjall` ruled out.
- **The `directories` crate's GitHub repo is archived** (moved to Codeberg) and imposes an XDG-ism
  on Windows. Still recommended, but know what you're adopting.

---

## Answered by Josh — 2026-09-21

1. **Native Windows.** Not WSL. All four plans stand as written; the ~40% saving is deliberately
   declined so Claude Code keeps running as the existing `claude.cmd` install. *(L1 Q1)*
2. **Sessions survive the UI closing only, not the daemon dying.** *(L1 Q2, L2 Q1)* — a daemon
   restart leaves panes blank, as nebula's does. Layer 1 does **not** double; no grid→VT serializer
   is needed for v1; Layer 2's store holds no scrollback.
3. **Claude Code only.** *(L4 Q1)* — the harness table collapses to one entry and M4.6 (harness
   config file) is cut from v1. Status detection is HTTP-hooks-only with no screen-scraping
   fallback to build, since no second harness needs one.
4. **Worktrees are first-class — but optional per project.** *(L2 Q4, L4 D6)* — this is **not**
   Layer 4's D6 as written. See below.

### Worktrees: first-class, but not mandatory

Josh: *"there will be some projects where we will not use worktrees, so we need to allow for that."*

So a session lives in **either** a worktree we created **or** the repo's own working directory,
and the difference is visible all the way up:

- **Tree shape.** The middle level is not always present. `project → worktree → session` and
  `project → session` must both render, and rollup has to work across a ragged tree. Layer 3's D4
  assumed a uniform three-level tree; **done at M3.1** — both shapes render and the rollup crosses
  them, pinned by a test.
- **Cleanup asymmetry — the important one.** We may remove a worktree we created. We must **never**
  remove, reset or prune the user's own working directory. Ownership has to be recorded on the
  session at creation, not inferred later from the path.
- **Layer 4 D6 ("we own them") holds only for the worktree case.** For a plain-cwd session we own
  nothing: no branch creation, no cleanup, no reconcile.
- **Layer 2's M2.4** keeps its full size (worktree discovery and reconcile are still needed), and
  gains a nullable worktree on the session entity plus an explicit `created_by_us` flag.

### Moved out of the line — the restore series *(2026-09-23)*

**M1.4 and M1.7 are no longer M1 milestones.** They ask the same question twice — how exactly does
a session come back? — and the answer is currently "it does not have to", because sessions survive
the UI closing and not the daemon dying (Josh's answer 2, below). Most of M1.4 was built anyway,
thinly, when M3.5 pulled a daemon forward; M1.7 was marked cuttable where it stood.

They are **R1 and R2** in [01-foundation.md](01-foundation.md), kept together with what would bring
them back: a daemon you can restart in place, a pane that survives rebuilding the daemon itself, or
a session count where losing them all to a restart stops being an inconvenience. A cut would have
thrown away the reasoning; a series keeps it.

## Still open

Nothing from the original list. The last of it was answered while Layer 4 was being built:

5. **Agents run unattended.** *(L4 Q2, answered 2026-09-23)* — sessions launch with permission
   prompts off, so "stopped, wants you" is rare: it is left to the agent asking a question outright
   or sitting idle. Two consequences, both taken: the guard against a stale "someone is waiting"
   notice matters much less, and knowing when a turn is *genuinely* finished matters more, because
   a long unattended run with subagents behind it is exactly where a premature green dot costs
   something. It is a value on each launch rather than a fork in the design, so a session that
   wants prompts on is a field away.

### Recommendations on the rest, to decide without asking

- ~~**Pipe DACL at M2.1, not M2.6.**~~ **Done at M3.5**, where the transport was built: the pipe
  names this user and nobody else. It was half a day and it was a data-exposure hole; deferring it
  to M2.6 would only have risked forgetting it.
- ~~**No remote/ssh sessions in v1.** A yes would need a third transport designed now.~~ **Reversed
  at M3.21 (2026-10-11)**, for `merger-app` on a rented Linux box: the transport turned out to be the
  existing wire over an ssh child's stdin and stdout, to a `wf-daemon relay` beside the host's daemon,
  with the app keeping one link per machine. See M3.21 in [03-tui.md](03-tui.md).
- **Daemon does not outlive logoff.** Matches nebula.
- **Ship the pinned ConPTY redistributable** (~4 MB, `conpty.dll` + `OpenConsole.exe`) beside the
  binary. Saying no means VT fidelity varies silently by the user's Windows build. *(L1 D2b)*
- **One indented tree, not Miller columns.** Nebula actually ships three columns; the tree is what
  the README describes and what Josh asked for, and it's cheaper. *(L3 fork)*
- **Do not adopt sessions we didn't launch.** Reintroduces every settings-clobber problem. *(L4)*

---

## Critical path

Task 1 is done, so this is now live. The useful property of these plans is that **Layer 2 and
Layer 3 can run for a while with no Layer 1 at all**:

```
M0  toolchain ✔ done · workspace skeleton ✔ done · CI matrix ✔ done
     │
     ├── M2.1 ✔ done ── M2.2 store ✔ done ── M2.3 deltas ✔ ── M2.4 git ✔ done
     │         (no Layer 1 dependency)
     │
     ├── M3.0 something on screen ✔ done ── M3.1 tree ✔ done ── M3.2 app skeleton ✔ done
     │         └── M3.3 pane widget ✔ done (local scaffold: alacritty_terminal + portable-pty)
     │               └── M3.4 typing + paste ✔ done (backend: termina)
     │
     └── M1.1 spawn under ConPTY ── M1.2 Windows hardening ✔ ── M1.3 emulator ✔ (thin)
                                                            │
                        M2.5 registry + PTY plane ✔ ────────┘
                        M3.5 pane on a real session ✔ done ─┘
                          (thin M2.0/2.1/2.3/2.5 and M1.3 pulled forward to get there;
                           03-tui.md's M3.5 says what is left of each)
                          └── M3.6 scrollback + mouse ✔ done (M1.3's line numbers pulled forward)
                                  │
                        M4.0 launch ✔ ── M4.1 hook channel ✔ ── M4.2 status machine ✔
                                  └── M4.3 worktrees ✔ ── M4.4 prompts ✔ ── M4.5 hardening ✔
```

**M4.2 was the milestone that makes this feel like the product**, and it landed on 2026-09-23 with
the rest of Layer 4 around it: yellow while the agent works, red when it wants you, green when it
finishes. What that took, and the three things that only showed up against the real CLI, is
recorded against M4.0–M4.5 in [04-agents.md](04-agents.md).

**Layer 2's own remaining line landed later the same day** — M2.1, M2.2 and M2.4 together, because
they are one complaint: the daemon did not look after itself between runs. The app now starts one
for itself, the projects and checkouts survive a restart with ownership intact, a folder is added
from inside the app, and git has the last word on which checkouts exist.

**Layer 2 closed the next day, with Layer 1's hardest milestone in the same batch** *(2026-09-24)*
— M2.5, M2.6 and M1.2, because all three are "what happens to a session's processes". A session
that has ended can be started again, once; ending one ends everything it started, on both
platforms; a finished session nobody has read gives its terminal back while keeping its row; and a
client checks who is answering on the pipe before it says anything. **L1's open question 1 is
answered by that middle one**: native Windows is viable, because a session's whole process tree
really does end with it there. See M1.2 in [01-foundation.md](01-foundation.md) and M2.5/M2.6 in
[02-daemon.md](02-daemon.md).

**Everything still open is listed once, with ids, in [05-tickets.md](05-tickets.md)** *(2026-09-24)* —
the milestones that remain, and the loose ends gathered out of every finished entry's "not done"
list so they can be named and batched.

**And that list now has an end on it** *(2026-09-30)*. Josh's call: **build out everything still
open, then start using the app daily and let the bugs come from use.** Nothing is triaged away —
the four remaining "found on the way" rows are taken rather than weighed, the hand-testing
afternoon moves to last because it is the acceptance pass, and the restore series (R1, R2, T24)
stays parked with its trigger intact because nothing on the way to the finish line brings a
restartable daemon any closer. The order, the sizes and what "finished" means are in
[05-tickets.md](05-tickets.md) under **The finish line**; what happens to this plan afterwards is
under **After the list**. These documents become a log at that point, not a queue.

### M0 — the CI matrix ✔ **DONE 2026-09-23**

*(the plan said half a day with nothing blocking it; the workflow file was an hour, and the rest
of the evening was what its first run found)*

Everything else M0 owed was already done: the toolchain (Task 1) and the workspace skeleton, which
M3.0 built and which serves M1.0 and M2.0 as well. This is written down here, rather than left as
a line inside Layer 2's M2.0 entry, because it is a repo-wide job that no layer owns and it had
acquired a second customer. **M3.2's two structural rules — no file over 500 non-test lines (L3
D2, Rule 3) and the terminal library named in two files only (L3 D1) — are `cargo test` tests,
not CI scripts**, precisely so they did not sit dormant until this landed. Running the suite runs
them, and CI has no step of its own for either.

**As built:** `.github/workflows/ci.yml` — `windows-latest` + `ubuntu-latest`, on every push to
`main` and every pull request, running exactly the three commands a commit here already has to
pass: `cargo fmt --check`, `cargo lint` (the alias in `.cargo/config.toml`, so CI and a developer
share one definition) and `cargo test --workspace --no-fail-fast`. rustup reads
`rust-toolchain.toml` on the runner, so the toolchain there is the one a developer gets.

**The first run was red on both machines, for different reasons, and both were real:**

- **Linux had never been built.** It compiled and linted clean the first time — the `cfg(unix)`
  halves written blind at M3.5 were right — but the unix listener proved a socket live by
  *connecting* to it, and every such probe left one dead connection in a live daemon's accept
  queue. The transport test accepted the probe instead of its client and wrote into nothing. It
  is now what D4 asked for in the first place (02-daemon.md): a `flock`'d lock file beside the
  socket, which the kernel drops with the process, so a socket file found without the lock is
  stale by definition and removed. In production the probe was survivable — the daemon's
  handshake reads EOF and drops the connection — which is why nothing had noticed.
- **A Windows runner's temp directory is `C:\Users\RUNNER~1\...`.** Git answers in long names, so
  the worktree test found the checkout it had just cut was "a sibling of nothing". The daemon
  already spells every path one way (`tidy`, M2.4); the two test helpers that build repositories
  under the temp directory now do the same. Reproduced on this machine by pointing `TEMP` at an
  8.3 alias, which this volume still generates — worth remembering as the way to see what a
  runner sees.

Neither leg showed everything the first time, because `cargo test` stops at the first crate with
a failure; `--no-fail-fast` is there so one run says it all. **The second run was green on Windows
and red on Linux seven more times**, one of them real:

- **The daemon sent every prompt as a *bracketed* paste, markers and all, whether or not the child
  had asked for them** (mode 2004). Claude Code asks, so nothing had noticed; `sh` does not, took
  `ESC [ 2 0 0 ~` as the first word of its command line — "not found" — and the `exit` behind it
  never happened, which is what four agent tests were waiting for. It now brackets only when the
  child has asked, which is what a terminal does and what the app's own paste into a pane already
  did (`encode_paste`, M3.4).
- The other three were tests written with Windows in mind: a scrollback test typed before `sh` had
  put up its prompt, so the first row shared a line with it; and two add-a-folder tests typed a
  drive path, which is relative on Linux and got the working directory put in front of it.

The third run was green on both.

Two things learned that are not in the workflow file:

- `rustup target add x86_64-unknown-linux-gnu` is enough for
  `cargo clippy --target x86_64-unknown-linux-gnu --all-targets --all-features -- -D warnings`
  to type-check and lint the Linux build from this machine, no linker needed. It caught nothing
  this time and would have caught a compile error before a push.
- The repository is private, and Actions bills a Windows minute as two.

*Works now:* a push runs the suite green on Windows and Linux; a file pushed over 500 lines, or a
`crossterm` import in a third file, turns it red on both.

Two things to do early because they are cheap and de-risk a lot:

- ~~**M3.0 is half a day and puts something on screen.** Do it first for morale.~~ **Done
  2026-09-22** — `wf-tui` draws, resizes and quits in Windows Terminal. The workspace it created
  (`crates/*`, `reference` excluded, ratatui pinned once in `[workspace.dependencies]`) is the
  M0/M1.0/M2.0 skeleton as well; the CI matrix, the last of M0, landed 2026-09-23.
- ~~**Spike the `Stop` hook payload before M4.2.**~~ **Done 2026-09-23, and the answer was no.**
  `background_tasks` is empty **on `Stop`**: one arrived carrying an empty list while two subagents
  were demonstrably still running. But `SubagentStart` and `SubagentStop` are hooks in their own
  right and both carry an `agent_id` — and `SubagentStop` carries the whole live list besides — so
  the gate is a set of live ids that the agent itself keeps honest. Twenty lines, and better
  evidence than the `Stop` payload would have been. `spikes/subagent-probe` holds the run. *(L4)*

---

## Windows traps found, worth not rediscovering

| Trap | Consequence | Source |
|---|---|---|
| Build Tools 2022 installs to `Program Files (x86)`, not `Program Files` — and `vswhere` reports an `installationPath` mid-install, before the compiler exists | A path test says "no MSVC" on a machine that has it. Use `vswhere -requires ...VC.Tools.x86.x64`; for install-finished, check `link.exe`. See Task 1 | Task 1 |
| `Event::Paste` never fires on Windows (crossterm reads `INPUT_RECORD`s, never ANSI input) | **Multi-line paste into an agent submits after line one.** Product-relevant. **Fixed at M3.4 by moving to `termina`**, which reads VT input on Windows and delivered a real paste in Windows Terminal, VS Code's terminal and conhost | L3 |
| `KeyEventKind::Release` emitted unconditionally on Windows | Every key fires twice unfiltered | L3 |
| Windows Terminal never sets `COLORTERM` (MS issue open since 2021; fix PR closed unmerged 2026-09-02) | Any COLORTERM truecolor check reports "no" on our primary target | L3 |
| `Command::new("claude")` fails on Windows — install is `claude.cmd` + an extensionless sh script; `CreateProcess` only appends `.exe` | We need our own PATH+PATHEXT resolution, absolute path handed to Layer 1 | L4 |
| **And resolving to the `.cmd` is only half a fix.** A batch file runs through `cmd.exe /c <command line>`, and `cmd` strips the outer quotes off a line that starts with one and does not end with one — which is every launch with arguments. The path breaks at its first space: `'C:\Program' is not recognized`. **Follow the npm shim to the real program instead** (it names a `%dp0%`-relative `.exe` on one line); then there is no `cmd` in the launch at all | Found live at M4.0, after the shell-based tests all passed | L4 |
| A full-screen agent TUI asks for application cursor keys, so Down is `ESC O B`, not `ESC [ B` | Anything sending raw keys to one — a test, a script — answers the wrong item on a menu. The app's own encoder (M3.4) is right; nothing else is | L4 |
| Command-hook shell is machine-dependent (ran under `/usr/bin/bash` here, eating backslash paths) | Same JSON behaves differently per box — HTTP hooks sidestep it | L4 |
| ConPTY `INHERIT_CURSOR` blocks until something answers a DSR-CPR, and portable-pty answers nothing | Blocks M1.1 unless handled | L1 |
| `HPCON` can't be handed to another process | Per-session supervisor processes are a unix-only idea; survivability must be at the data level | L1 |
| `tokio::net::UnixStream` is `cfg(unix)`; no AF_UNIX in Rust std on Windows | Named pipes, and the `0700 runtime dir` auth model has no Windows equivalent | L1→L2 |
| `process-wrap` 10.0 does Job Objects but doesn't compose with portable-pty (which spawns the child itself) | ~150 lines per platform are ours | L1 |

Nebula has **zero** Windows support — no `cfg(windows)` anywhere in the crate, `sh -lic`,
`nix::setsid`, and macOS/iTerm2 workarounds including a 2-second mode re-assert timer we should
not port. Every item above is ours to solve with no prior art in the reference.

---

## Scale check

What we are choosing not to inherit:

| | nebula | proposed |
|---|---|---|
| Protocol version | 40 | 1 |
| Request variants | 43 | 15 |
| Entity types | 6 | 3 |
| Store migrations | 27 (incl. columns for deleted features) | 0 — JSON |
| Daemon crate | 20,142 lines | — |
| TUI crate | ~17,500 production lines, 45 modules | — |
| Hook installer | 1,024 lines | <100 |

Layer 4 proposes **14 "never build"** and **5 "maybe later"** cuts. Headline: PR rows + issues
modal (~6,000 lines), agent presets (~2,100 lines), cloud/ssh/tunnels, update checks,
session-title sync, auto-title-by-prompt-injection (it spends your tokens to fill a UI label), the
agent-facing `nebula worktree`/`spawn`/`open` CLI, background-session detection, Cursor/Pi/Muse
harnesses, model catalogues, prompt history. **Nothing is applied — all of it is yours to approve.**
