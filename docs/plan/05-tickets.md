# Tickets — what is left, as a list you can start from

*(2026-09-24)* Layers 3 and 4 have landed in full and Layer 2 is down to its tail, so the plan is
no longer the useful shape for "what next". This file is. It holds two kinds of thing: the
**milestones still open**, which keep their milestone names and are described in their own layer
documents, and the **loose ends** — the "not done" lines trailing finished milestones, gathered
here and given ids so one can be named the way a milestone is ("Start T4"). A loose end's home
entry is the authority on what it is; the line here is the pointer.

When one lands, strike it here and write it up against its home entry, the way the milestones are.

## Milestones still open

| Id | What | Where | State |
|---|---|---|---|
| M1.1 | Spawn under a PTY, both platforms | [01-foundation.md](01-foundation.md) | The substance exists inside the daemon via `portable-pty`. What is left is the verification the entry asked for: resize reaching the child, and answering ConPTY's startup DSR-CPR deliberately rather than by luck. |
| ~~M1.2~~ | ~~Windows PTY hardening~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-24.** A job object per session on Windows and the process group on unix, the graceful→forceful escalation, no exit code for a session we ended, and a test that watches a grandchild die. The ConPTY pair is fetched by a script rather than shipped, for want of an install layout. |
| M1.3 | The screen dumper | [01-foundation.md](01-foundation.md) | The emulator is done (M3.5, M3.6). `dump()` — grid to VT bytes — is not, and only R2 needs it. |
| M1.5 | Detached host + single-instance lock | [01-foundation.md](01-foundation.md) | Delivered by M2.1 in all but one line: nobody has watched a detached daemon survive its terminal closing on Linux. |
| M1.6 | Conformance harness | [01-foundation.md](01-foundation.md) | Nothing built. Recorded byte logs from real CLIs on both platforms, golden renders, the top-anchored DECSTBM case. Overdue by the entry's own rule. |
| ~~M2.5~~ | ~~Session registry, remainder~~ | [02-daemon.md](02-daemon.md) | **Done 2026-09-24.** Starting a session again — an agent resumes, anything else re-runs — behind one spawn gate, as a row of its own. Rebinding was declined with its reason. |
| ~~M2.6~~ | ~~Lifecycle hardening, remainder~~ | [02-daemon.md](02-daemon.md) | **Done 2026-09-24.** Finished sessions nobody has read give their terminals back; live ones never do. The graceful kill landed with M1.2. The client checks who answered (T5). D6's measurement is moot — hooks post over HTTP and spawn nothing. |
| ~~M2.7~~ | ~~Agent seam~~ | [02-daemon.md](02-daemon.md) | **Recorded 2026-09-24.** Delivered by Layer 4 and now written up against its entry, including the two places it came out differently: the harness is data rather than a trait object, and `wf _report` was never built because hooks post over HTTP. |
| R1, R2 | The restore series | [01-foundation.md](01-foundation.md) | Parked on purpose. Comes back the day the daemon has to be restartable in place. |

## Loose ends

Each came out of a finished milestone's "not done" list. *Home* is the entry that explains it.

| Id | What | Home | Batch |
|---|---|---|---|
| T1 | **Hand-testing in Windows Terminal, VS Code and conhost.** Wheel delivery under termina's VT input, the light palette by eye, automatic dark/light over a real OSC 11 round trip, the ASCII frame in conhost. | M3.4, M3.6, M3.7 in [03-tui.md](03-tui.md) | Hands |
| T2 | **Clicks inside the pane are not forwarded to the child.** Wheel only, so Claude Code's click-to-place-cursor does nothing through the pane. Small change in `update/mouse.rs`. | M3.6 in [03-tui.md](03-tui.md) | Hands |
| T3 | **Nothing has watched the interactive first launch.** The live test runs the CLI non-interactively, so the trust prompt a person actually meets is unproven. | M4 in [04-agents.md](04-agents.md) | Hands |
| T4 | **A large paste holds up the daemon's connection loop.** `Input` writes to the PTY synchronously. Flagged before Claude Code sees 100KB prompts. | M3.5 in [03-tui.md](03-tui.md) | Daemon I/O |
| ~~T5~~ | ~~**Pipe squatting on Windows.**~~ **Done 2026-09-24 with M2.6.** The client asks the pipe which process is serving it and refuses anything but this user's — including a server it cannot ask about. | M3.5 in [03-tui.md](03-tui.md), M2.6 | Daemon I/O |
| T6 | **Two apps starting in one instant both truncate `daemon.log`** and one writes past the other's end. | M2.1 in [02-daemon.md](02-daemon.md) | Daemon I/O |
| T7 | **A request made while the link is down is dropped, not queued** — including a "forget this project" confirmed mid-reconnect, which goes nowhere and says nothing. | M2.1 in [02-daemon.md](02-daemon.md), M3.5 | Daemon I/O |
| T8 | **Store hardening.** No `.bak` generation; no retry when an antivirus scan makes the rename `ACCESS_DENIED`. Neither has been provoked. | M2.2 in [02-daemon.md](02-daemon.md) | Daemon I/O |
| T9 | **Forgetting a project loses checkout ownership.** The row is where "we cut this one" lives; adding the project back finds the checkouts and marks them all not ours. The honest fix remembers cut checkouts past the project that held them. | M2.2 in [02-daemon.md](02-daemon.md) | Store |
| T10 | **A checkout row's name does not follow a branch rename.** | M2.4 in [02-daemon.md](02-daemon.md) | Store |
| T11 | **Nobody has watched Claude Code emit `OSC 9;4`.** If it does not, cancel detection quietly does nothing and the symptom is a yellow dot after Esc. Ten minutes with a byte log. | M4.5 in [04-agents.md](04-agents.md) | Emulator trust |
| T12 | **Terminal-reset recovery.** A child that resets the host terminal out from under the app is unhandled; wants a redraw-everything path. | M3.7 in [03-tui.md](03-tui.md) | Emulator trust |
| T13 | **Permission-mode badge.** Every payload carries `permission_mode` and the row has room; deferred until a launch can choose, since today it would distinguish nothing. | M4 in [04-agents.md](04-agents.md) | Later |
| T14 | **No test drives a panic mid-frame.** The M3.0 hook is the whole story. | M3.7 in [03-tui.md](03-tui.md) | Later |
| T15 | **Nothing has run on Linux.** The unix half of containment, reaping and starting again is type-checked for the linux target with warnings fatal, and has never executed: this machine is Windows and none of it has been pushed, so no CI run exists for it. | M1.2 in [01-foundation.md](01-foundation.md) | Hands |
| T16 | **The assign-after-spawn window.** A child that forks in the microseconds between `CreateProcess` returning and the job assign escapes the job. The race-free fix needs a fork of the PTY crate. | M1.2 in [01-foundation.md](01-foundation.md) | Later |
| T17 | **Nothing here has been watched by hand.** Starting a session again, letting go of finished ones, and the overnight soak the entry asks for are covered by tests and by nobody's eyes. | M2.5, M2.6 in [02-daemon.md](02-daemon.md) | Hands |

## Batches

Groupings that share a reason, so one Gate 1 can cover several:

- ~~**Process containment — M1.2, M2.5, M2.6.**~~ **Done 2026-09-24**, as one batch, which is how
  they were built: starting a session again under a spawn gate, then the job object and the process
  group with the graceful escalation on top of them, then letting go of what finished sessions
  hold. L1's open question 1 — whether native Windows is viable — is answered yes by M1.2: a
  session's whole process tree ends with it on Windows, which was the risk the question was about.
- **Emulator trust — M1.6, M1.3, T11, T12.** Fixtures, the dumper that would be tested against
  them, and the two "does the CLI actually send what we handle" checks.
- **Daemon I/O — T4, T6, T7, T8.** Small, all on the daemon's I/O path, none needing Layer 1.
  (T5 was one of these and landed with M2.6.)
- **Hands — T1, T2, T3, T15, T17.** Everything that needs a person with a mouse and a clipboard
  rather than a test, plus the two that need a machine this is not and a night this was not: a
  push, so Linux runs the suite, and a morning after, so somebody can see what the daemon is
  holding. Not a build; an afternoon and a list of what was seen.
- **Store — T9, T10.** Two changes to what a row remembers.
- **Closeouts — M1.1, M1.5.** Paragraphs, not code, plus one Linux observation. (M2.7 was one of
  these and was written up with M2.6.)
