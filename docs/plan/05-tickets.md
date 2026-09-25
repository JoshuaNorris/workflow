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
| ~~M1.1~~ | ~~Spawn under a PTY, both platforms~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-24.** Both verifications, read off a real child under a real pseudoconsole: a resize reaches it, growing and shrinking, and its cursor query is answered by something a test fails without. `ptycat` was never built and never will be — the substance is the daemon's session. |
| ~~M1.2~~ | ~~Windows PTY hardening~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-24.** A job object per session on Windows and the process group on unix, the graceful→forceful escalation, no exit code for a session we ended, and a test that watches a grandchild die. The ConPTY pair is fetched by a script rather than shipped, for want of an install layout. |
| M1.3 | The screen dumper | [01-foundation.md](01-foundation.md) | The emulator is done (M3.5, M3.6). `dump()` — grid to VT bytes — is not, and only R2 needs it. |
| M1.5 | Detached host + single-instance lock | [01-foundation.md](01-foundation.md) | Delivered by M2.1 in all but one line: nobody has watched a detached daemon survive its terminal closing on Linux. |
| ~~M1.6~~ | ~~Conformance harness~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-24.** Five recordings with golden renders — PowerShell and Claude Code on Windows, `vim`/`top`/`bash` on the Ubuntu — each also replayed a byte at a time. The scroll-region case is asserted rather than recorded, and it settled the disagreement: alacritty gets it right, both halves. |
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
| ~~T3~~ | ~~**A new worktree opens a modal nothing answers.**~~ **Done 2026-09-24.** A checkout we cut is marked trusted in the CLI's own config before the CLI starts, so a task the app begins now begins working. Three things the ticket did not know, each of which would have made it silently do nothing: the config is per account rather than one file, the key is forward-slashed rather than spelled the Windows way, and trust already reaches a worktree from the repository it was cut from — so for a repository the person has used, nothing is written at all. Watched under a real pseudoconsole, three times, for no tokens. | M4, M4.5 in [04-agents.md](04-agents.md) | Start to finish |
| ~~T4~~ | ~~**A large paste holds up the daemon's connection loop.**~~ **Done 2026-09-24, and it was worse than the ticket said.** It holds up the whole daemon, not one connection — one runtime thread — and it was a seize-up rather than a delay, because the writer sat behind a lock the session's reader thread takes, and that reader is the only thing that makes the child read. Each session now owns a writing thread with a two-lane queue in front, so the emulator's answers and the interrupt that ends a session never queue behind a paste. `Prompt` was the other door into the same bug and went the same way. | M3.5 in [03-tui.md](03-tui.md) | Daemon I/O |
| ~~T5~~ | ~~**Pipe squatting on Windows.**~~ **Done 2026-09-24 with M2.6.** The client asks the pipe which process is serving it and refuses anything but this user's — including a server it cannot ask about. | M3.5 in [03-tui.md](03-tui.md), M2.6 | Daemon I/O |
| ~~T6~~ | ~~**Two apps starting in one instant both truncate `daemon.log`**~~ **Done 2026-09-24.** It is appended to now, so two starts interleave and the loser's "already running" line survives. The single-instance lock was never going to catch this: it is taken by the daemon, after the spawn, in a third process. A cap came with it, because truncation was the only thing that had ever bounded the file — and it is honestly a cap on restarts, not on growth. | M2.1 in [02-daemon.md](02-daemon.md) | Daemon I/O |
| ~~T7~~ | ~~**A request made while the link is down is dropped, not queued**~~ **Done 2026-09-24.** The sharp case was not "while down": a confirmed "forget this project" was thrown out as stale *after* the connection was already back, because the client emptied its pending requests on finishing the handshake. Deliberate actions are held across a reconnect and sent; keys and resizes are still dropped. The choice lives on the wire type and the match is exhaustive, so the next message added cannot silently default to being discarded. Held five seconds, then said out loud. | M2.1 in [02-daemon.md](02-daemon.md), M3.5 | Daemon I/O |
| ~~T8~~ | ~~**Store hardening.**~~ **Done 2026-09-24.** A bounded retry on the two steps a virus scanner can refuse, one previous generation kept — as a copy, not a move, which is the one place the brief was wrong — and a temporary file that no longer outlives a failed attempt, since the leftover was itself what made the next attempt likelier to fail. A save that fails *permanently* is still only a log line; that was left out on purpose and the cheap half of it is written up. | M2.2 in [02-daemon.md](02-daemon.md) | Daemon I/O |
| ~~T9~~ | ~~**Forgetting a project loses checkout ownership.**~~ **Done 2026-09-25, by reversing what this row called the honest fix.** Remembering cut checkouts past the project that held them can only match them back by path, and paths get reused — which is how the app would come to believe it cut something it never cut. So the claim is spent at the moment of forgetting instead: a project with checkouts we cut offers to put them away first, in a panel that no longer promises what the box would break. Review turned up a box that could be ticked on a terminal too short to draw it, and under that a panel that had been clipping its own last sentence since it was written. | M2.2 in [02-daemon.md](02-daemon.md) | Store |
| ~~T10~~ | ~~**A checkout row's name does not follow a branch rename.**~~ **Done 2026-09-25.** Read on the sweep that already lists the worktrees, so no new subprocess. When git reports no name — every rebase, every detached head — the row goes on showing the last real name rather than the bare commit id, which is knowingly less than the whole truth for a minute and better to look at than hex. | M2.4 in [02-daemon.md](02-daemon.md) | Store |
| ~~T11~~ | ~~**Nobody has watched Claude Code emit `OSC 9;4`.**~~ **Answered 2026-09-24: it does not.** No `OSC 9` in a recorded two-turn session, and the sequence is not in the CLI binary either. So cancel detection does nothing today, exactly as feared. What to do instead is **T18**. | M4.5 in [04-agents.md](04-agents.md) | Emulator trust |
| T12 | **Terminal-reset recovery.** A child that resets the host terminal out from under the app is unhandled; wants a redraw-everything path. | M3.7 in [03-tui.md](03-tui.md) | Emulator trust |
| T13 | **Permission-mode badge.** Every payload carries `permission_mode` and the row has room; deferred until a launch can choose, since today it would distinguish nothing. | M4 in [04-agents.md](04-agents.md) | Later |
| T14 | **No test drives a panic mid-frame.** The M3.0 hook is the whole story. | M3.7 in [03-tui.md](03-tui.md) | Later |
| ~~T15~~ | ~~**Nothing has run on Linux.**~~ **Done 2026-09-24**, by pushing: the suite is green on ubuntu-latest and windows-latest, so the unix containment, reaping and restart tests have now run somewhere. | M1.2 in [01-foundation.md](01-foundation.md) | Hands |
| T16 | **The assign-after-spawn window.** A child that forks in the microseconds between `CreateProcess` returning and the job assign escapes the job. The race-free fix needs a fork of the PTY crate. | M1.2 in [01-foundation.md](01-foundation.md) | Later |
| T17 | **Nothing here has been watched by hand.** Starting a session again, letting go of finished ones, and the overnight soak the entry asks for are covered by tests and by nobody's eyes. `scripts/soak.ps1` now takes the night's samples so the morning is a table rather than a glance; the sitting is still owed, and T3 and T20 are waiting on the same sitting. | M2.5, M2.6 in [02-daemon.md](02-daemon.md) | Hands |
| ~~T18~~ | ~~**A cancelled turn has no signal at all**~~ **Done 2026-09-24.** Both halves were confirmed empty — no progress sequence, and no hook either — so the row now reads the silence: a session marked as working whose screen has shown nothing for a minute says `stalled`, "gone quiet", never "finished". A guess, worded as one, and taken back by anything the agent says next. | M4.5 in [04-agents.md](04-agents.md) | Emulator trust |
| T19 | **A fixture ages the day the CLI's UI changes** and nothing says so. The recordings in `wf-screen/tests/fixtures` are of one version of each program; re-recording is a person's job and is on nobody's list. | M1.6 in [01-foundation.md](01-foundation.md) | Later |
| T20 | **The hooks the red dot depends on have never fired.** **Half done 2026-09-24:** the reading of them now comes out of the CLI (v2.1.282) rather than out of the docs — `worker_permission_prompt` was missed entirely, `PermissionDenied` and the elicitation pair were never asked for, and matching the bare word `permission` would have reddened a row for something being *granted*. And `WORKFLOW_HOOK_LOG` makes a live run keep every payload, refusals included. **What is left is the run itself**: no permission prompt has ever reached this app, so the late-notice grace has still never met a real notification. Needs a person at the keyboard, with T17. | M4.5 in [04-agents.md](04-agents.md) | Start to finish |
| T21 | **A crash on a background thread tidies the terminal up while the app carries on drawing into it.** The hook M3.0 installed is process-wide, not thread-aware: a panic on *any* thread runs the whole leaving sequence — off the alternate screen, cursor back, mouse reporting off — and then the render loop, which is still alive and has a frame in hand, draws into the shell the person is now looking at. That is worse than the crash it is handling: the app looks like it is working while writing over something else. Found 2026-09-24 while reading the hook for T14, which exercises the *drawing* thread, where the hook is correct. | M3.0, M3.7 in [03-tui.md](03-tui.md) | Found on the way |
| T22 | **A handful of findings are pinned to one version of the CLI and nothing says so.** What Claude Code does and does not emit (`OSC 9;4`, T11), which hook events exist and what their notification types are called (T20, read out of v2.1.282), where its config lives and how the trust key is spelled (T3) — all of it was read off one build, all of it is load-bearing, and none of it is recorded against a version anywhere the code can see. The day the CLI changes, the red dot or a task start goes quiet and nothing points at why. More useful than re-recording fixtures (T19), and the same shape of problem. | M4, M4.5 in [04-agents.md](04-agents.md) | Found on the way |

## Batches

Groupings that share a reason, so one Gate 1 can cover several:

- ~~**Process containment — M1.2, M2.5, M2.6.**~~ **Done 2026-09-24**, as one batch, which is how
  they were built: starting a session again under a spawn gate, then the job object and the process
  group with the graceful escalation on top of them, then letting go of what finished sessions
  hold. L1's open question 1 — whether native Windows is viable — is answered yes by M1.2: a
  session's whole process tree ends with it on Windows, which was the risk the question was about.
- **Emulator trust — ~~M1.6~~, M1.3, ~~T11~~, T12, ~~T18~~.** **Mostly done 2026-09-24**: the
  fixtures exist, the "does the CLI actually send what we handle" check came back *no*, and what a
  cancelled turn is allowed to look like has been decided and built. What is left is the dumper
  the fixtures would test, and terminal-reset recovery.
- ~~**Daemon I/O — T4, T6, T7, T8.**~~ **Done 2026-09-24**, as one batch. Small, all on the daemon's I/O path, none needing Layer 1. (T5 was one of these and landed with M2.6.) Two of the four turned out to be worse than their tickets: T4 stops the whole daemon rather than one connection, and T7's real case is a confirmed action discarded *after* the link came back. The other two were as described.
- **A task, start to finish — ~~T3~~, T20, T17, and T1 for free.** *(Started 2026-09-24.)*
  **T3 is done and T20 is half done**; what is left of both is the same hour at the keyboard that
  T17 is, which is why they were one batch.

  One question: **does a task you start actually run, and does the tree tell you the truth about
  it?** Until that afternoon the normal case was an agent that never stops — permissions bypassed,
  the red dot all but unused. That is now reversed, and three things on the newly-primary path are
  unproven or broken: a fresh worktree stops on a dialog nothing answers (T3), the two hooks the
  red dot is made of have never fired anywhere (T20), and nobody has watched any of it by hand
  (T17). They are the same person at the same keyboard, so splitting them wastes the setup. T1 is
  wheel delivery and palette checks by eye and rides along free.
- **Hands — T2.** What is left of the old Hands batch once the three above are taken out of it: a
  mouse, a clipboard and a change to how a click is spelled.
- ~~**Store — T9, T10.**~~ **Done 2026-09-25.** Two changes to what a row remembers, and the larger of them was a decision rather than a fix: T9's ticket named the wrong answer, and building it would have armed the app to delete a folder it never made. The batch also turned up the staleness check watching a directory that is not there under two of the three shapes a project can take — see M2.4 — which had never worked and was not what anyone set out to fix.
- **Found on the way — T21, T22.** *(Raised 2026-09-25.)* Neither came off a milestone's "not done" list; both were turned up by work on something else, which is why they are here rather than against an entry. They share nothing but that — one is a crash-handling bug, the other is a whole class of finding with no expiry date on it — so they are a batch only in the sense that somebody has to decide whether they are worth a morning.
- **Closeouts — ~~M1.1~~, M1.5.** Paragraphs, not code, plus one Linux observation. (M2.7 was one
  of these and was written up with M2.6. M1.1 turned out not to be a paragraph — the two
  verifications it was owed needed a probe and two tests, and they are done.)
