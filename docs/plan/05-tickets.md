# Tickets — what is left, as a list you can start from

*(2026-09-24)* Layers 3 and 4 have landed in full and Layer 2 is down to its tail, so the plan is
no longer the useful shape for "what next". This file is. It holds two kinds of thing: the
**milestones still open**, which keep their milestone names and are described in their own layer
documents, and the **loose ends** — the "not done" lines trailing finished milestones, gathered
here and given ids so one can be named the way a milestone is ("Start T4"). A loose end's home
entry is the authority on what it is; the line here is the pointer.

When one lands, strike it here and write it up against its home entry, the way the milestones are.

*(2026-09-30)* And it is now a list with an end on it — see **The finish line** below. Every
open row gets built, in a stated order, and then the app goes into use and this file changes
its job.

## The finish line — build the list out, then start using it

*(2026-09-30.)* **Decision: everything still open here gets built before the app goes into daily
use.** Not triaged one morning at a time — built. Then the app gets used in earnest, and from
that day bugs come out of use rather than out of this file.

The reasoning is about where a problem is cheapest to meet. What is left is small — five rows of
code, one observation, and an afternoon at the keyboard — and carrying it into daily use means
running a tool while holding a private register of things known to be wrong. That register does
not survive contact with a busy week: a known bug becomes a surprise six weeks later, and the
record of why it was acceptable is gone. Finishing the list is cheaper than remembering it.

Three things that changes:

- **"Found on the way" stops being a maybe.** T22, T25, T26, T27 and T28 were written as five
  separate questions deserving five separate answers. They are now five jobs in a queue. The
  arguments recorded against each still stand as the reason it is small, not as a reason to skip
  it.
- **The sitting is the last thing rather than one thing among many.** T1, T17 and what is left of
  T20 are the first honest use of the finished app, so they come *after* the code. Checking a
  click by hand before T25 lands means checking it twice.
- **Parked is not the same as unfinished.** The restore series (R1, R2) and the dumper's two holes
  (T24) wait on the day the daemon has to be restartable in place. That day has not arrived,
  nothing below brings it closer, and building them now would be building against a guess about
  what a restart will need. They are deferred with a stated condition, which is a finished state
  for a plan to leave something in.

### The order, and why it is this one

| | Work | Size | Why here |
|---|---|---|---|
| ~~1~~ | ~~**T26** — start the daemon off the render loop~~ **done 2026-09-30** | an hour | `spawn_blocking` is the whole fix, it is the first thing anybody feels at startup, and it touches nothing else. Cheapest thing on the list. |
| ~~2~~ | ~~**T28** — move `Daemon::exited` out of `daemon.rs`~~ **done 2026-09-30** | an hour | Fifteen lines of headroom left, and the rule fires on whoever is mid-sentence. Do it while nothing is being added, not while something is. Widening `deltas` to `pub(crate)` is the decision inside it. |
| ~~3~~ | ~~**T27** — shut the daemons down in `agent.rs`, and split the file~~ **done 2026-09-30** | half a day | Fifteen daemons and their children in one process with no shutdown. Everything after this point adds test runs on top of it, and it is the one row that gets *worse* the longer the list takes. |
| ~~4~~ | ~~**T25** — carry modifiers through to the child's click~~ **done 2026-09-30** | half a day | The only open row that reports something wrong rather than missing, and `input::Mouse` has to grow a modifier field before the spelling can say anything. Must land before the sitting, because the sitting is where a Ctrl+click would be tried. |
| ~~5~~ | ~~**T22** — pin the CLI findings to a version the code can see~~ **done 2026-09-30** | half a day | More a decision than a change: where the version goes, what happens when it does not match, and how loud that is. Worth doing before the sitting so the sitting is run against a build the record names. |
| ~~6~~ | ~~**M1.5** — watch a detached daemon outlive its terminal on Linux~~ **done 2026-09-30** | an hour | The last line Layer 1 owes. One observation on the WSL2 Ubuntu, not a build. Folded in here because it is at a desk and needs no agent. |
| ~~8~~ | ~~**T29** — stop the daemon inheriting the app's handles~~ **done 2026-09-30** | half a day | Added to the line on 2026-09-30, after T26 turned it up. Out of order because it was not known when the order was written; it goes before the sitting, not after. |
| 7 | **The sitting — T1, T17, what is left of T20** | an afternoon | Described in full under *A task, start to finish* below. Free half first, then the parts that spend tokens. |

Rows 1–3 are cheap, self-contained, and get worse with waiting. Rows 4 and 5 change what the app
does or what the repo knows, so they want the clear head. Row 6 is a thing to watch rather than a
thing to build. Row 7 is the acceptance pass for all six, which is why it is last: anything it
turns up is part of finishing, not the first bug report.

**Rows 1–5 landed on 2026-09-30, and the list got longer rather than shorter.** They were built in
parallel streams split by crate — `wf-tui`, `wf-daemon`, `wf-agent` — because nothing in one
stream touches another's files, and the plan-doc write-ups were kept central so five hands did not
invent five voices. The sizes were about right. What was not right is the tickets: **four of the
five were wrong about something load-bearing**, and in two cases the thing the ticket asked for
was declined and something else built instead. T28's proposed `pub(crate)` would have given
the whole crate the one verb that breaks the delta guarantee. T27's "fifteen daemons" load was
never there, and the bug underneath it was that asking a `#[tokio::test]` to shut anything down on
its way out could never have worked. That is the argument for writing a ticket's reasoning down
and then re-reading it before building, which this list has now done to itself three times (T9 and
T12 were the others).

T22's was the fourth: it named three findings pinned to one build, and there were eleven pinned to
two, with the facts the green dot rests on carrying no version at all.

They raised **eight new rows, T29–T36**. **T29 joined the finish line** — it is the only row so
far that has actually cost wall-clock time, and it undercuts a property the launcher's own header
claims — and is being built as row 8. The rest read as after-the-line work, except **T34**, which
is a live-run question and folds into the sitting: the CLI declares 33 hook events and this app
asks for 13, and three of the twenty look like answers to problems we invented heuristics for.

### What "finished" means

The plan is finished the day all three are true:

1. **Milestones still open** holds nothing that is not parked — M1.5 struck, R1/R2 left as they are.
2. **Loose ends** holds no open row — T22, T25, T26, T27, T28 struck, and T1, T17, T20 struck by
   the sitting having happened. T24 stays, pinned to R2's door.
3. The sitting has been done once, end to end, and what it found is either fixed or written down
   as a row here with a reason it was not.

**Point 1 is true as of 2026-09-30. Point 2 is not, and will not be** — the work raised nine rows
of its own (T30–T41, less the two that were built), so the line cannot be "no open row" any more.
Read it instead as: **no open row that was known when the line was drawn.** That is satisfied
except for the sitting. Point 3 is the whole of what remains, and it is Josh's afternoon rather
than anybody's ticket.

Each of rows 1–7 is still its own piece of work and still enters at Gate 1. Deciding to build all
of them is not the same as deciding what any one of them is.

## What a desk cannot tell you

*(2026-09-25.)* Worth reading before trusting a green run. In one evening, **pushing found four
things that every local run had been passing**, and none of them was subtle once seen:

- a test fixture spelled the Windows way, which could never have matched on Linux;
- letting go of a session closing its terminal while holding the lock the only draining thread
  needs — a deadlock that would have wedged the whole daemon;
- an agent registered in the daemon's map *after* its child was already talking, so a first word
  was looked up, not found, and dropped in silence;
- a test asserting a count of a Windows process tree whose shape is not ours to control.

Two reasons this machine is a poor witness, both structural rather than bad luck. **It is one
platform**: the daemon's unix half, the process group, the reaping and the restart have never run
anywhere but a runner. And **it is idle and fast**: three of the four above are races that a loaded
machine loses and an unloaded one wins, and one of them — proved by reverting the fix — passed
**40 times in a row** locally while failing on the runner.

So: **"it passed locally" is not evidence** about anything on the daemon's threading, the reaper,
or anything that spawns a child. Push it. And when something does fail on a runner and not here,
the first job is to find out whether it is a regression, not to make it pass — on 2026-09-25 that
question had a surprising answer twice, once each way.

There is a Linux machine for the harder questions: WSL2 Ubuntu 24.04 on `codingjosh`, native Rust,
`/bin/sh` is dash as on `ubuntu-latest`, reached with `wsl.exe -d Ubuntu`. The fixture recipes in
`crates/wf-screen/tests/fixtures` name it too.

## Milestones still open

| Id | What | Where | State |
|---|---|---|---|
| ~~M1.1~~ | ~~Spawn under a PTY, both platforms~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-24.** Both verifications, read off a real child under a real pseudoconsole: a resize reaches it, growing and shrinking, and its cursor query is answered by something a test fails without. `ptycat` was never built and never will be — the substance is the daemon's session. |
| ~~M1.2~~ | ~~Windows PTY hardening~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-24.** A job object per session on Windows and the process group on unix, the graceful→forceful escalation, no exit code for a session we ended, and a test that watches a grandchild die. The ConPTY pair is fetched by a script rather than shipped, for want of an install layout. |
| ~~M1.3~~ | ~~The screen dumper~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-25, and it lands with no caller** — only R2 needs it and R2 is parked. Worth it anyway because the round trip tests the *emulator*, which does have callers, and it caught a tab case nothing else had. Review found two silent losses that are `Grid`'s rather than the dumper's — pending wrap and the wrapped-line flag — so a dump is not yet enough for a restore that survives a resize, and the module says so. |
| ~~M1.5~~ | ~~Detached host + single-instance lock~~ | [01-foundation.md](01-foundation.md) | **Closed 2026-09-30, watched on the WSL2 Ubuntu, and it found a hole.** The pty master was closed by hand so the hangup was real, and **a negative control died of it** — the same daemon binary without `process_group(0)` — which is what makes the survivor evidence rather than a coincidence. The survivor served a real handshake and snapshot afterwards, a second launch was refused by the `flock`, a stale socket was recovered twice, and an app in a brand-new pty picked the session up. The hole is **T38**. |
| ~~M1.6~~ | ~~Conformance harness~~ | [01-foundation.md](01-foundation.md) | **Done 2026-09-24.** Five recordings with golden renders — PowerShell and Claude Code on Windows, `vim`/`top`/`bash` on the Ubuntu — each also replayed a byte at a time. The scroll-region case is asserted rather than recorded, and it settled the disagreement: alacritty gets it right, both halves. |
| ~~M2.5~~ | ~~Session registry, remainder~~ | [02-daemon.md](02-daemon.md) | **Done 2026-09-24.** Starting a session again — an agent resumes, anything else re-runs — behind one spawn gate, as a row of its own. Rebinding was declined with its reason. |
| ~~M2.6~~ | ~~Lifecycle hardening, remainder~~ | [02-daemon.md](02-daemon.md) | **Done 2026-09-24.** Finished sessions nobody has read give their terminals back; live ones never do. The graceful kill landed with M1.2. The client checks who answered (T5). D6's measurement is moot — hooks post over HTTP and spawn nothing. |
| ~~M2.7~~ | ~~Agent seam~~ | [02-daemon.md](02-daemon.md) | **Recorded 2026-09-24.** Delivered by Layer 4 and now written up against its entry, including the two places it came out differently: the harness is data rather than a trait object, and `wf _report` was never built because hooks post over HTTP. |
| R1, R2 | The restore series | [01-foundation.md](01-foundation.md) | Parked on purpose, and **confirmed parked 2026-09-30** when everything else was taken: nothing on the finish line brings a restartable daemon closer, so building these now would be building against a guess. Comes back the day the daemon has to be restartable in place. **Read T24 first:** the dumper R2 depends on is built and has two known holes that are `Grid`'s rather than its own. |

## Loose ends

Each came out of a finished milestone's "not done" list. *Home* is the entry that explains it.

| Id | What | Home | Batch |
|---|---|---|---|
| T1 | **Hand-testing in Windows Terminal, VS Code and conhost.** Wheel delivery under termina's VT input, the light palette by eye, automatic dark/light over a real OSC 11 round trip, the ASCII frame in conhost. | M3.4, M3.6, M3.7 in [03-tui.md](03-tui.md) | Hands |
| ~~T2~~ | ~~**Clicks inside the pane are not forwarded to the child.**~~ **Done 2026-09-25**, and it was the small change the ticket said. Press and release go out as one write, because the input layer never surfaces a release and because two writes can come apart. Left button only and no modifiers — Ctrl+click is reported as a plain click, which is wrong rather than missing, and is **T25**. Whether a pane click should take the keyboard is still open. | M3.6 in [03-tui.md](03-tui.md) | Hands |
| ~~T3~~ | ~~**A new worktree opens a modal nothing answers.**~~ **Done 2026-09-24.** A checkout we cut is marked trusted in the CLI's own config before the CLI starts, so a task the app begins now begins working. Three things the ticket did not know, each of which would have made it silently do nothing: the config is per account rather than one file, the key is forward-slashed rather than spelled the Windows way, and trust already reaches a worktree from the repository it was cut from — so for a repository the person has used, nothing is written at all. Watched under a real pseudoconsole, three times, for no tokens. **Correction 2026-09-25:** the claim made here that agents no longer launch with `bypassPermissions` was half true — resuming one did, until the divergence was fixed. | M4, M4.5 in [04-agents.md](04-agents.md) | Start to finish |
| ~~T4~~ | ~~**A large paste holds up the daemon's connection loop.**~~ **Done 2026-09-24, and it was worse than the ticket said.** It holds up the whole daemon, not one connection — one runtime thread — and it was a seize-up rather than a delay, because the writer sat behind a lock the session's reader thread takes, and that reader is the only thing that makes the child read. Each session now owns a writing thread with a two-lane queue in front, so the emulator's answers and the interrupt that ends a session never queue behind a paste. `Prompt` was the other door into the same bug and went the same way. | M3.5 in [03-tui.md](03-tui.md) | Daemon I/O |
| ~~T5~~ | ~~**Pipe squatting on Windows.**~~ **Done 2026-09-24 with M2.6.** The client asks the pipe which process is serving it and refuses anything but this user's — including a server it cannot ask about. | M3.5 in [03-tui.md](03-tui.md), M2.6 | Daemon I/O |
| ~~T6~~ | ~~**Two apps starting in one instant both truncate `daemon.log`**~~ **Done 2026-09-24.** It is appended to now, so two starts interleave and the loser's "already running" line survives. The single-instance lock was never going to catch this: it is taken by the daemon, after the spawn, in a third process. A cap came with it, because truncation was the only thing that had ever bounded the file — and it is honestly a cap on restarts, not on growth. | M2.1 in [02-daemon.md](02-daemon.md) | Daemon I/O |
| ~~T7~~ | ~~**A request made while the link is down is dropped, not queued**~~ **Done 2026-09-24.** The sharp case was not "while down": a confirmed "forget this project" was thrown out as stale *after* the connection was already back, because the client emptied its pending requests on finishing the handshake. Deliberate actions are held across a reconnect and sent; keys and resizes are still dropped. The choice lives on the wire type and the match is exhaustive, so the next message added cannot silently default to being discarded. Held five seconds, then said out loud. | M2.1 in [02-daemon.md](02-daemon.md), M3.5 | Daemon I/O |
| ~~T8~~ | ~~**Store hardening.**~~ **Done 2026-09-24.** A bounded retry on the two steps a virus scanner can refuse, one previous generation kept — as a copy, not a move, which is the one place the brief was wrong — and a temporary file that no longer outlives a failed attempt, since the leftover was itself what made the next attempt likelier to fail. A save that fails *permanently* is still only a log line; that was left out on purpose and the cheap half of it is written up. | M2.2 in [02-daemon.md](02-daemon.md) | Daemon I/O |
| ~~T9~~ | ~~**Forgetting a project loses checkout ownership.**~~ **Done 2026-09-25, by reversing what this row called the honest fix.** Remembering cut checkouts past the project that held them can only match them back by path, and paths get reused — which is how the app would come to believe it cut something it never cut. So the claim is spent at the moment of forgetting instead: a project with checkouts we cut offers to put them away first, in a panel that no longer promises what the box would break. Review turned up a box that could be ticked on a terminal too short to draw it, and under that a panel that had been clipping its own last sentence since it was written. | M2.2 in [02-daemon.md](02-daemon.md) | Store |
| ~~T10~~ | ~~**A checkout row's name does not follow a branch rename.**~~ **Done 2026-09-25.** Read on the sweep that already lists the worktrees, so no new subprocess. When git reports no name — every rebase, every detached head — the row goes on showing the last real name rather than the bare commit id, which is knowingly less than the whole truth for a minute and better to look at than hex. | M2.4 in [02-daemon.md](02-daemon.md) | Store |
| ~~T11~~ | ~~**Nobody has watched Claude Code emit `OSC 9;4`.**~~ **Answered 2026-09-24: it does not.** No `OSC 9` in a recorded two-turn session, and the sequence is not in the CLI binary either. So cancel detection does nothing today, exactly as feared. What to do instead is **T18**. | M4.5 in [04-agents.md](04-agents.md) | Emulator trust |
| ~~T12~~ | ~~**Terminal-reset recovery.**~~ **Closed 2026-09-25 by not building it.** A child cannot reset the host terminal: the app never sees its raw output. Built instead what the fear was reaching for — Ctrl+L redraws everything and re-asserts the app's modes, a resize re-asserts the routine ones, and the two sets differ on purpose because restating the alternate screen clobbers xterm's saved cursor. The key is no longer eaten by the help screen. | M3.7 in [03-tui.md](03-tui.md) | Emulator trust |
| ~~T13~~ | ~~**Permission-mode badge.**~~ **Done 2026-09-25, and it still distinguishes nothing** — every row says `edits` until a launch can choose, which was the argument for deferring it and is kept in the entry rather than lost. The ticket was wrong that every payload already carried the mode: nothing did, and the wire, the node, the row and the view all grew a field. It is read back out of the argv rather than off the plan, so a harness with no such flag says nothing. | M4 in [04-agents.md](04-agents.md) | Later |
| ~~T14~~ | ~~**No test drives a panic mid-frame.**~~ **Done 2026-09-25, and it proves little, which was the argument against it** — drawing cannot change state, so a panic there is the safest one in the app. It earns its space by failing against a broken hook rather than only a missing one; the first version passed a hook that installed and did nothing. The worse case, a panic on a background thread, is T21. | M3.7 in [03-tui.md](03-tui.md) | Later |
| ~~T15~~ | ~~**Nothing has run on Linux.**~~ **Done 2026-09-24**, by pushing: the suite is green on ubuntu-latest and windows-latest, so the unix containment, reaping and restart tests have now run somewhere. | M1.2 in [01-foundation.md](01-foundation.md) | Hands |
| ~~T16~~ | ~~**The assign-after-spawn window.**~~ **Done 2026-09-25, and the race is still there** — the race-free placement needs a fork of the PTY crate and we did not fork it. Two of the three kernel calls came out of the window, which is microseconds against a startup of hundreds of milliseconds. The part that pays is that an escape is now reported: a transitive walk at the reap, refusing a recycled parent id, and saying out loud when it could not ask. | M1.2 in [01-foundation.md](01-foundation.md) | Later |
| T17 | **Nothing here has been watched by hand.** Starting a session again, letting go of finished ones, and the overnight soak the entry asks for are covered by tests and by nobody's eyes. `scripts/soak.ps1` now takes the night's samples so the morning is a table rather than a glance; the sitting is still owed, and T3 and T20 are waiting on the same sitting. | M2.5, M2.6 in [02-daemon.md](02-daemon.md) | Hands |
| ~~T18~~ | ~~**A cancelled turn has no signal at all**~~ **Done 2026-09-24.** Both halves were confirmed empty — no progress sequence, and no hook either — so the row now reads the silence: a session marked as working whose screen has shown nothing for a minute says `stalled`, "gone quiet", never "finished". A guess, worded as one, and taken back by anything the agent says next. | M4.5 in [04-agents.md](04-agents.md) | Emulator trust |
| ~~T19~~ | ~~**A fixture ages the day the CLI's UI changes**~~ **Done 2026-09-25, and deliberately not automated** — three of the five differ on every recording, so a schedule trades a stale golden for a churning one. Each recording now carries a sidecar saying what it is a picture of, with a pasteable command line, and a recording without one fails the suite by name. Recovery corrected the record twice: `bash` was never re-recorded and its recorder is gone from the tree, and a rebuilt scratch file had a precomposed accent where the log has a combining one. | M1.6 in [01-foundation.md](01-foundation.md) | Later |
| T20 | **The hooks the red dot depends on have never fired.** **Half done 2026-09-24:** the reading of them now comes out of the CLI (v2.1.282) rather than out of the docs — `worker_permission_prompt` was missed entirely, `PermissionDenied` and the elicitation pair were never asked for, and matching the bare word `permission` would have reddened a row for something being *granted*. And `WORKFLOW_HOOK_LOG` makes a live run keep every payload, refusals included. **What is left is the run itself**: no permission prompt has ever reached this app, so the late-notice grace has still never met a real notification. Needs a person at the keyboard, with T17. | M4.5 in [04-agents.md](04-agents.md) | Start to finish |
| ~~T21~~ | ~~**A crash on a background thread tidies the terminal up while the app carries on drawing into it.**~~ **Done 2026-09-25.** The app learns twice — an atomic write the instant before the first restoring byte, which stops the drawing, and a second hook behind the printer that records the thread and wakes the loop — because the terminal library runs our hook *before* the panic message, so one notification has to lose one of two races. Review caught the fix writing the leaving sequence into the shell a second time, visibly so on `cmd.exe`, which is the same bug in different clothes. | M3.0, M3.7 in [03-tui.md](03-tui.md) | Found on the way |
| ~~T22~~ | ~~**A handful of findings are pinned to one version of the CLI and nothing says so.**~~ **Done 2026-09-30, and the ticket undercounted in three directions.** It was two builds, not one — T11 off v2.1.281, T20 and T3 off v2.1.282. It names three findings; there are **eleven**, and the worst are not among the three: the hook spike's facts, including the `background_tasks` rule the whole green dot rests on, had no version recorded at all. And the cost premise was false in the useful direction — the launch already walks the npm shim, so `package.json` two directories along holds the version in 1.5 KB and `claude --version` is never run. One table in `wf-agent/src/known/findings.rs`, a row per fact saying the build, the files it is spent in, **what a person sees when it stops being true**, and how to look again; a line in `daemon.log` on the first launch when the installed build differs, and a second when a payload arrives the code cannot place — which is the better signal and the ticket does not ask for it. A version string in these crates that the table does not hold now fails the suite by name. **Installed CLI is 2.1.286; all three findings re-checked by grep and none re-pinned**, because a grep is weaker than a watch and the behavioural halves need T17's sitting. | M4, M4.5 in [04-agents.md](04-agents.md) | Found on the way |
| ~~T23~~ | ~~**`cargo test -p wf-tui` cannot pass on its own, and failing once blocks the next run.**~~ **Done 2026-09-25.** The test builds the daemon itself now, refuses to run against one it did not start, and kills what it started on every path out including a panic. **The fix was the address, not the cleanup:** the test used a per-process-id instance, which can never collide — which is exactly why an orphan was invisible. It is a fixed name per checkout now, so a leftover is found in hundredths of a second with a message naming the pipe, the likely cause and the pid out of the daemon's own log. | M3.4 in [03-tui.md](03-tui.md) | Found on the way |
| T24 | **A dumped screen loses two things the grid never held, and no test can see it.** A cursor parked past the last column after a full row replays without the pending wrap, so the next byte the child writes lands in the wrong place — `abcdefgh` then `Z` gives `Z` on the next line live and `abcdefgZ` restored. And `Grid` has no equivalent of alacritty's `WRAPLINE`, so a restored pane reflows differently from the original the first time anybody resizes it. **The two grids compare equal**, which is why the round trip is green and will stay green: both are what the wire type does not carry, not what `dump` forgets, so the fix is a change to `Grid` and to everything that serialises it. Only **R2** needs this, and R2 is parked — this row exists so it is on the list rather than only inside a finished milestone. Raised 2026-09-25 with M1.3. | M1.3 in [01-foundation.md](01-foundation.md) | Restore |
| ~~T25~~ | ~~**A modified click is reported to the child as a plain one.**~~ **Done 2026-09-30.** Shift, alt and ctrl now reach the child inside the button number where xterm puts them, and so does Shift+wheel. `input::Mouse` grew a `mods` field that **nothing of ours reads** — no gesture in the app means anything different with ctrl held — carried only so the report can be true. Two things the ticket did not know: the legacy *release* needs them too, or a child matching a bare button 3 believes the button is still down; and a key and a click now deliberately disagree about shift, with two different xterm numberings, which is written down at both ends. Right and middle stay out and are **T30**. | M3.6 in [03-tui.md](03-tui.md) | Found on the way |
| ~~T26~~ | ~~**Starting the daemon blocks the render loop.**~~ **Done 2026-09-30, and `spawn_blocking` was the whole fix as the ticket said** — the rest of the link task was checked rather than assumed, and `transport::connect` is sub-millisecond. Two things came with it: the runtime is built by hand now, because the attribute cannot name the blocking pool and an unnamed pool reports a panic as the library rather than the job; and a doc comment that said a launcher panic reads as `main` stopped being true. The test was watched failing with the fix backed out. Writing it cost ten minutes to T23's trap in new clothes, and what the orphan did is **T29**. | M3.4 in [03-tui.md](03-tui.md) | Found on the way |
| ~~T27~~ | ~~**`wf-daemon/tests/agent.rs` runs fifteen daemons and none is shut down.**~~ **Done 2026-09-30, and the ticket was wrong about why it mattered.** The load it describes was never there — peak console hosts was bounded by the thread count, not the test count, before and after — and it was fourth or fifth slowest, not first. The real bug was that asking could never have worked: `run` is a spawned task and a `#[tokio::test]` stops polling the instant its body returns, so the shutdown at the end of `run` was never reached once. Teardown is synchronous now, on every path out. One file became four plus a harness, split by question. **The leak that was real is on disk and the ticket never mentions it** — 4,256 temp directories on this machine, 18 per run, now none; the rest of the suite still does it (**T31**). Wall time got worse, 2.1s → 4.3s, because cargo runs binaries serially. | M4 in [04-agents.md](04-agents.md) | Found on the way |
| ~~T28~~ | ~~**`wf-daemon/src/daemon.rs` is fifteen lines from the limit.**~~ **Done 2026-09-30, and the ticket named the wrong price.** 485 → 316 + 204, cut where the question changes: the daemon itself, and the rows plus the stream of changes to them. The proposed `pub(crate)` on `deltas` was **declined** — it is a broadcast sender, so widening it hands the crate `subscribe()` as well as `send()`, and the whole no-missed-no-doubled guarantee rests on subscribing happening under the world lock with nothing but privacy enforcing it. A `pub(crate) fn announce` instead: a door for the one safe verb. Also learned: a submodule sees its parent's private fields, so the split itself cost no visibility at all. | M2 in [02-daemon.md](02-daemon.md) | Found on the way |
| ~~T29~~ | ~~**A daemon the app starts inherits every inheritable handle the app was holding.**~~ **Done 2026-09-30, and the premise is a test now rather than a claim.** The Windows spawn is ours: a `STARTUPINFOEXW` with one `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` naming the two handles the daemon is meant to have, and `CreateProcessW` direct. `bInheritHandles` stays `TRUE` — it must, the list is only read when inheritance is on — and the list is what narrows it. **The cheaper lever the ticket did not consider was weighed and refused:** clearing the inherit flag on the handles we hold is a denylist, mutates handles the app does not own process-wide, and is the same `unsafe` surface anyway. A test proves `std::process::Command` really does hand a child handles it was never given, and will say so if that ever changes. Also narrowed on purpose: the daemon is found by path, never on `PATH` (**T39**). The marking window is unlocked (**T37**). **Checked rather than assumed: the daemon side does not have this bug** — `portable-pty` spawns with `bInheritHandles = 0`. | M3.4 in [03-tui.md](03-tui.md) | Found on the way |
| T30 | **Right and middle buttons in the pane.** The deliberate remainder of T25, and the line held for a reason: carrying modifiers finishes a report the app already makes, where right and middle are a report it does not make at all. Each needs a `MouseKind`, an arm in `chord.rs`, and — the part that is a question rather than a change — an answer to what a right-click over the *tree* should do, which the left button already has and which is not obvious. Raised 2026-09-25 in T2's review, narrowed 2026-09-30 by T25. | M3.6 in [03-tui.md](03-tui.md) | Found on the way |
| T31 | **Nothing ever clears the test scratch in `%TEMP%`, and it has been accumulating since the project started.** 4,256 directories on this machine when T27 started — 3,517 `workflow-test-*` and 739 `workflow-repo-*`. The agent tests clean up after themselves now; `wf-daemon/tests/projects.rs`, `daemon.rs`, `contain.rs` and `wf-tui/tests/launch.rs` all still mint `workflow-*-{pid}` keyed to a pid that changes every run, and none removes what it made on a failing path. The fix is probably one shared helper putting everything under a single per-run parent and removing it in a destructor, not twenty `remove_dir_all` calls. ~~**The existing 4,256 are still there**~~ — **swept 2026-09-30**, by which point a day of test runs had taken it to **4,557** directories and 6.3 MB; nothing was running, none failed, none came back. That is the symptom cleared, not the cause: the row stays open until the other four test files stop minting them. The sweep is safe only with no daemon and no app running. Found 2026-09-30 in T27. | M4 in [04-agents.md](04-agents.md) | Found on the way |
| T32 | **The 500-line rule does not look at `tests/`, and the test tree is where the long files now are.** `structure.rs` walks every crate's `src/` only. `wf-daemon/tests/projects.rs` is 718 lines, `daemon.rs` 593, `contain.rs` 538, and T27's new `tests/harness/mod.rs` is 621 — all over a limit that exists because at 500 the right split is obvious and at 3,000 it never is, which is as true of a test file as a source one. **A decision rather than a refactor:** a harness that is mostly doc comments is not the same animal as a source file, and the rule would fire on four files the day it was extended. Found 2026-09-30 in T27. | M3.2 in [03-tui.md](03-tui.md) | Found on the way |
| T33 | **`Daemon::end_sessions` gives its terminals back by refcount, the way `shutdown` used to.** T27 fixed `shutdown` to call `let_go()` on each session rather than leaving the pseudoconsole to whichever reference drops last; the reclaim path still has the old shape. Smaller, because the rows are removed at the same moment so nothing new can attach — but it is the same two lines of reasoning written in one place and not the other, and the next person to read one will assume the other. Found 2026-09-30 in T27. | M2.6 in [02-daemon.md](02-daemon.md) | Found on the way |
| T34 | **The CLI declares 33 hook event schemas and this app asks for 13.** Read off 2.1.286 by grep on 2026-09-30, while re-checking T22's findings. Three of the twenty we ignore look load-bearing: **`TeammateIdle`**, which on its name is close to the signal T18 invented a one-minute silence heuristic to stand in for; **`PostToolUseFailure`**, because if `PostToolUse` does not fire for a tool that failed then a granted permission on a failing tool never produces `ToolDone`, and the row's recovery from red depends on the agent happening to do something else — the exact shape T20 fixed on the *denied* side; and **`TaskCreated`/`TaskCompleted`**, possibly a better subagent gate than our own live-id set. **Whether these are new since 2.1.282 or were simply never looked for cannot be told from a grep.** A live-run question, so it belongs with T17's sitting. | M4.5 in [04-agents.md](04-agents.md) | Start to finish |
| T35 | **A withdrawn or renamed hook event is undetectable, and that is the dangerous direction.** T22's surprise line catches a `notification_type` the app cannot place; it cannot catch an event the CLI has *stopped sending*, because the symptom is nothing arriving — which is also true of a renamed event, a changed trust-key spelling and a moved config path, three of T22's eleven rows. **One cheap experiment decides whether a check is possible at all:** does the CLI complain about an unknown hook name in a `--settings` file? If it does, that is a free check at launch and the whole class closes. Twenty minutes, no tokens. Found 2026-09-30 in T22. | M4.5 in [04-agents.md](04-agents.md) | Found on the way |
| T36 | **The version standing has nowhere to be seen in the app.** Today it is a line in `daemon.log` at the first launch — the right place for somebody who already knows to look there and the wrong place for everyone else. Needs a field on what the daemon hands the app at handshake (`wf-core` wire type), set in `wf-daemon`, shown in `wf-tui`: three crates, and a decision about where the tree already tells a person something is off. Found 2026-09-30 in T22. | M4 in [04-agents.md](04-agents.md), M3 | Found on the way |
| ~~T38~~ | ~~**On Linux our data directory has no boundary, and the agent's hook token is in it.**~~ **Fixed 2026-09-30, and watched on the box that found it.** `wf_core::dirs::private_dir` owns it — **the socket directory's own helper, lifted where the rest of the tree can reach it**, so there is one implementation of "a directory of ours" rather than a second pattern; the four writers that each made their own part now route through it. A directory already too open is **narrowed**, which is the half that matters, because `create_dir_all` never touches an existing mode and every prior run made it `0755`; one owned by somebody else is refused. It walks up to the root of our own tree and no further. The token file additionally gets `0600`, set again while it is still empty, because a mode on an open applies only to a file that open creates. Watched with the real daemon on the Ubuntu: `0755` → `0700` on both levels, `~/.local/share` untouched, socket dir unregressed. | M1.5 in [01-foundation.md](01-foundation.md), M2.1 | Found on the way |
| T37 | **Nothing coordinates two spawners in the app, and the standard library's lock is private.** T29's Windows launcher marks two handles inheritable for the length of one `CreateProcessW` and puts them back. During that window any *other* `CreateProcess` in this process would be handed them — the documented race the standard library guards with a mutex of its own that nothing outside it can take. Today `wf-tui` starts exactly one kind of process, so the window is closed by there being nobody to race, which is a fact about today's app rather than a property of the code. The day a second thing spawns — an editor, a hook, "reveal in explorer" — it is real, and it will not announce itself. One mutex around the marking and the spawn, or a note the day it stops being hypothetical. Found 2026-09-30 in T29. | M3.4 in [03-tui.md](03-tui.md) | Found on the way |
| T39 | **`WORKFLOW_DAEMON` quietly became a path rather than a name.** T29's launcher passes `lpApplicationName` and does no `PATH` search, where `Command` used to — a deliberate narrowing, because a hand-rolled program search fails in the worst direction. Every caller already passes an absolute path, so nothing changed in practice, but the override's contract narrowed and the only place that says so is the function's own doc comment. Either refuse a bare name with a message that says "a path, not a name on `PATH`", or bring the search back deliberately. Smaller than T37. Found 2026-09-30 in T29. | M3.4 in [03-tui.md](03-tui.md) | Found on the way |
| T40 | **Running the suite on the Linux box from a git *worktree* gives four red tests that have nothing to do with your change.** A worktree's `.git` is a *file* pointing at a Windows path under `C:/Users/...`, which Linux cannot resolve, so `git` itself fails inside it — and `worktree::tests::{the_repository_this_runs_in_is_one, listing_worktrees_finds_at_least_the_checkout_we_are_in}` plus `reconcile::tests::{a_git_appearing_beside_a_plain_folder_is_asked_about_again, a_project_registered_on_a_subdirectory_finds_the_repository_above_it}` all fail on the environment rather than the code. **A direct trap for anyone following the "there is a real Linux box" advice**, which is advice this file gives. Either skip those four when `git -C .` cannot read the checkout, or write the condition down beside the WSL recipe. Found 2026-09-30 in T38. | M2.4 in [02-daemon.md](02-daemon.md) | Found on the way |
| T41 | **`session::writing::tests::an_answer_the_child_is_waiting_for_goes_ahead_of_a_paste` is timing-shaped and flaked once.** On Windows under full-suite load, then passed four of four alone and in a clean full-suite re-run. It asserts a byte count reached while a 1ms-per-chunk sink is still writing, so a scheduler hiccup is enough. **Exactly the shape "What a desk cannot tell you" warns about**, and the natural failure rate is unmeasurable from here — it wants a runner, or a rewrite that waits on the thing rather than on the clock. Found 2026-09-30 in T38. | T4's fix, M3.5 in [03-tui.md](03-tui.md) | Found on the way |

## Batches

Groupings that share a reason, so one Gate 1 can cover several:

- ~~**Process containment — M1.2, M2.5, M2.6.**~~ **Done 2026-09-24**, as one batch, which is how
  they were built: starting a session again under a spawn gate, then the job object and the process
  group with the graceful escalation on top of them, then letting go of what finished sessions
  hold. L1's open question 1 — whether native Windows is viable — is answered yes by M1.2: a
  session's whole process tree ends with it on Windows, which was the risk the question was about.
- ~~**Emulator trust — M1.6, M1.3, T11, T12, T18.**~~ **Finished 2026-09-25.** The fixtures exist, the "does the CLI actually send what we handle" check came back *no*, what a cancelled turn may look like has been decided and built, the dumper is written and lands with no caller, and T12 was closed by establishing that the thing it describes cannot happen. Two of the five were answered rather than built, which is a fair record of what this batch was for.
- ~~**Daemon I/O — T4, T6, T7, T8.**~~ **Done 2026-09-24**, as one batch. Small, all on the daemon's I/O path, none needing Layer 1. (T5 was one of these and landed with M2.6.) Two of the four turned out to be worse than their tickets: T4 stops the whole daemon rather than one connection, and T7's real case is a confirmed action discarded *after* the link came back. The other two were as described.
- **A task, start to finish — ~~T3~~, T20, T17, and T1 for free.** *(Started 2026-09-24; still
  owed.)* **T3 is done and T20 is half done**; what is left of both is the same hour at the
  keyboard that T17 is, which is why they were one batch.

  One question: **does a task you start actually run, and does the tree tell you the truth about
  it?** Until that afternoon the normal case was an agent that never stops — permissions
  bypassed, the red dot all but unused. That is now reversed, and three things on the
  newly-primary path are unproven or broken: a fresh worktree stops on a dialog nothing answers
  (T3), the two hooks the red dot is made of have never fired anywhere (T20), and nobody has
  watched any of it by hand (T17). They are the same person at the same keyboard, so splitting
  them wastes the setup. T1 is wheel delivery and palette checks by eye and rides along free.

  **What the sitting has to cover grew on 2026-09-25 and none of it is in the three rows above.**
  Everything built that day is tested and reasoned about and watched by nobody:
  - **Picking a task back up.** It asked for freedoms no unattended agent can enter, so a
    resumed task sat on a modal nothing could answer. Fixed, never seen working. Costs tokens.
  - **A click inside the pane** reaching the child, in three terminals (T2). And the thing that
    needs a decision rather than a check: a click on an *unlocked* pane moves the cursor, so it
    looks like it worked — and the next arrow key scrolls the tree and takes the pane off
    screen. Whether a click should take the keyboard is a question for the keyboard.
  - **Ctrl+L** putting the screen back, in Windows Terminal, VS Code and conhost — and from
    inside the help panel, which is where somebody would look for it.
  - **Dragging the window edge.** The repaint path changed and only a flicker you can see
    settles it.
  - **The overnight soak** (`scripts/soak.ps1 -Watch`, then `-Report`). Read the console-host
    count first: flat is the answer, climbing means finished sessions are not giving their
    terminals back. Then open the app — a daemon still running but no longer answering is worse
    than one that died, and no column can tell you that.

  Do the free half first, so anything broken turns up before the three that spend tokens.

  **2026-09-30: this is row 7, and it is the last thing before the app goes into use.** It moved
  behind the code rather than beside it for one reason — it is the acceptance pass, so running it
  against a tree that still owes T25 means checking a click, changing how clicks are reported, and
  checking it again. Whatever it turns up is part of finishing the plan; what turns up after it is
  the first bug report.
- ~~**Hands — T2.**~~ **Done 2026-09-25.** The last of the old Hands batch that was code rather than a person at a keyboard. What remains under that heading is the sitting itself — T1, T17 and what is left of T20 — which is an afternoon, not a ticket.
- ~~**Store — T9, T10.**~~ **Done 2026-09-25.** Two changes to what a row remembers, and the larger of them was a decision rather than a fix: T9's ticket named the wrong answer, and building it would have armed the app to delete a folder it never made. The batch also turned up the staleness check watching a directory that is not there under two of the three shapes a project can take — see M2.4 — which had never worked and was not what anyone set out to fix.
- ~~**Later — T13, T14, T16, T19.**~~ **Done 2026-09-25**, together with M1.3 and T12, as the two batches that emptied the deferred list. They were deferred for reasons that mostly still hold and two of them describe problems that do not exist as written; Josh chose to build them anyway, and the argument against each is recorded against its entry rather than dropped. What came out of them that nobody asked for: the resume path had been asking for a mode no unattended agent can enter, the escape window on Windows now reports what gets through it, and the fixtures say what they are pictures of.
- **The finish line, as it came out** *(2026-09-30)* — rows 1–6 and 8 built, row 7 is Josh's. Six
tickets and one observation, in five parallel streams split by crate, with the plan-doc write-ups
kept central so five hands did not invent five voices. **The list went from five open rows to
twelve.** That is not a failure of estimation: nine of the twelve were raised *by* the work, three
of them by reviewing it, and the two that cost the most — T29's handle inheritance and T38's open
directory — were both found by something else going wrong rather than by anyone looking. The
honest summary is that **finishing a list of things you predicted is how you find the things you
did not**, and the new rows are better evidence than the old ones because every one of them was
observed rather than foreseen.

What it says about the tickets themselves: **four of the six were wrong about something
load-bearing**, and twice the thing the ticket asked for was declined and something else built. A
ticket here is a good record of what somebody noticed and a poor specification of what to do, which
is the same thing the plan docs say about themselves.

**Restore — T24.** *(Raised 2026-09-25.)* Not a batch so much as a note pinned to R2's door. Nothing to do until the restore series wakes up, and one thing to read before it does.
- **Found on the way — ~~T21~~, T22, ~~T23~~, T25, T26, T27, T28.** *(Raised 2026-09-25; T21 and
  T23 done the same day.)* None came off a milestone's "not done" list. Every one was turned
  up by work on something else — three of them by *reviewing* work on something else — which is
  why they are here rather than against an entry, and they share nothing but that. The two taken
  on the day were the cheapest and the most dangerous: a test trap that cost twenty minutes every
  time it fired, and a crash on a background thread that put the terminal back and then kept
  drawing into it.

  **2026-09-30: the remaining four are all taken, and they are rows 1–5 of the finish line.** This
  was written as a batch only in the sense that somebody had to decide, one at a time, whether each
  was worth a morning. That decision has been made once for all of them. The argument recorded
  against each still stands — it is why each is an hour or a half-day rather than why any is
  skipped.
- **Closeouts — ~~M1.1~~, M1.5.** Paragraphs, not code, plus one Linux observation. (M2.7 was one
  of these and was written up with M2.6. M1.1 turned out not to be a paragraph — the two
  verifications it was owed needed a probe and two tests, and they are done.) **M1.5's observation
  is row 6 of the finish line**, grouped there with the other desk work rather than left as a
  heading of its own.

## After the list — bugs come from use, not from the plan

*(2026-09-30.)* The day the finish line is crossed, **this file stops being a queue.** The app goes
into daily use, and what is wrong with it is found by using it rather than by reading a plan.
That is a change of source, and it is worth writing down because the two kinds of row look alike
and are not alike.

**Everything above was predicted.** Each row was written by somebody who had just built the thing
next to it and could see what it did not cover. That is a good way to find a certain kind of
problem — a lock held too long, a file approaching a limit, a test that will flake on a loaded
runner — and a poor way to find the other kind. Nothing above is a row about the app being
*annoying to use*, because nobody has used it.

**Everything below the line will be observed**, which makes it better evidence and worse
described. A bug met in use arrives as "it did the wrong thing just now" rather than as a
paragraph with a cause. So:

- **Numbering continues at T29.** A bug found in use gets a row in *Loose ends* like any other,
  but its **Home** is the use that found it — the session, roughly when, what was on screen —
  rather than a milestone entry. Where the cause turns out to live is the answer, not the filing.
- **Write it down before diagnosing it.** The value of the row at the moment it is raised is the
  observation, and the observation is the part that decays. A guess at the cause recorded as if it
  were the cause is worse than no row: T9 and T12 both named the wrong answer in their own
  tickets, and both were caught only because somebody re-read them before building.
- **A row raised in use does not get a Gate 1 of its own if it is a one-liner.** Batch them the way
  the batches above work — by shared reason, not by arrival order — and gate the batch.
- **"It passed locally" is still worth nothing** on anything touching the daemon's threading, the
  reaper, or a spawned child. See *What a desk cannot tell you* above; using the app daily on one
  Windows machine does not make that machine a better witness, it only makes it a busier one.

The plan documents are a log from here on. They are the right place to read *why* something is the
way it is, and the wrong place to look for what to do next.
