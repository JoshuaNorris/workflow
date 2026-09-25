# Conformance fixtures (L1 M1.6)

Recordings of real programs, and the screen each one drew. `../conform.rs` plays
every `.log` back through `Screen` and compares the result with the `.screen`
beside it.

A fixture is named `<what>.<cols>x<rows>.log`. The size is in the name because a
recording replayed at a size it was never made at is a golden of nothing in
particular.

Three files per fixture:

| | |
|---|---|
| `<name>.log` | every byte the program sent, exactly as it arrived |
| `<name>.screen` | the screen those bytes drew — the golden |
| `<name>.recipe` | **how it was made, and what it was made from** |

## What is here, and where it came from

| Fixture | Platform | What it is for |
|---|---|---|
| `powershell.120x30` | Windows 11, ConPTY | What a Windows session actually opens with: `CSI 1t`, the startup cursor query, a device-attributes query, focus reporting and win32 input mode, then a coloured `Get-ChildItem` and two `Write-Host` colours. The prompt redraws the command line per keystroke, which is a lot of absolute cursor moves. |
| `claude-code.120x30` | Windows 11, ConPTY | Claude Code v2.1.281, interactively: alternate screen, synchronised output (`?2026`), bracketed paste, SGR mouse reporting for every motion, truecolour throughout, and two whole turns — one answered, one counting to forty. The pane this whole project exists to draw. |
| `vim.100x28` | Ubuntu 24.04 (WSL2) | Alternate screen, a full-height scroll region, `DECRQSS`, `DECRQM`, colour queries, application cursor keys, and a redraw that moves by relative cursor motion rather than absolute. |
| `top.100x28` | the same | A full-screen program on the **primary** screen that repaints in place: reverse video, a line that is rewritten every second, and a hidden cursor. |
| `bash.100x28` | the same | The ordinary case, and the one with the awkward characters: coloured `ls`, 256-colour and truecolour, italic, strikethrough, dim, a wide CJK run, a combining accent, hard tabs, a line long enough to wrap, and scrollback that has scrolled. |

## The recipes (T19)

Each fixture has a `.recipe` beside it: the exact program and its version, the
machine, the size, what was typed, and the day it was taken. `conform.rs`
refuses a recording that has no recipe, so a new fixture arrives with its
provenance or it does not arrive.

They were written on 2026-09-25, a day after the recordings, and most of what
is in them was **recovered** — from the recorder's own usage block, from what
git says about which commit touched which fixture, and mostly from the logs
themselves, which carry the version banners, the prompts, the commands as they
were echoed, and in `top`'s case the clock that gives away its refresh
interval. Where a thing is genuinely not recoverable — most of the delays
between keystrokes, three of the five `--for`s, the directory three of them ran
in — the recipe says `unknown` rather than a plausible-looking number.

Each recipe also carries one `command` line that can be pasted and run. Where
its timings are chosen rather than recorded, the recipe says so on the line
above: the `send` lines are the record, the `command` line is a way to
reproduce the content.

**The versions matter more than the recipes do.** A fixture is a picture of one
version of one program. When `vim` 9.2 or Claude Code 2.2 draws its screen
differently, the fixture has not gone wrong — it has gone *old*, and the recipe
is where somebody looking at a surprising diff finds out what it was old from.
Two of the five programs print their version into the recording itself
(`claude-code`, and `bash` through its prompt); for the other three the recipe
records what the machine had, noted a day after the fact and marked as such.

### Two scratch files that are gone

`bash` and `vim` both read something out of `/tmp` on the Ubuntu, and WSL clears
`/tmp` between boots. Neither survives. Both are **reconstructions from the
logs**, not the originals:

`/tmp/conform.txt`, which `vim` opened — 60 lines, 471 bytes, every line
`line N`:

    seq 1 60 | sed 's/^/line /' > /tmp/conform.txt

`/tmp/colours.sh`, which `bash` ran. Every escape and every byte of text below
is checked against the log; the shape of the script around them is not:

    #!/bin/sh
    printf '\033[31mred\033[0m \033[1;32mbold green\033[0m \033[4munderline\033[0m \033[7mreverse\033[0m\n'
    printf '\033[38;5;208m256-colour orange\033[0m \033[38;2;120;200;255mtruecolour\033[0m\n'
    printf '\033[3mitalic\033[0m \033[9mstrikethrough\033[0m \033[2mdim\033[0m\n'
    printf 'wide: 日本語 and combining: e\314\201\n'
    printf 'tab\tseparated\tcolumns\n'

**That last accent is `e` followed by U+0301** — the two octal escapes are its
UTF-8 bytes, `cc 81`, and `/bin/sh` writes them as they stand (checked). A
combining mark is the whole reason that line is in the fixture at all: a
precomposed `é` is one code point that needs none of the behaviour being
tested, so a reconstruction that quietly swapped one for the other would
reproduce the screen and lose the case.

## What is not here

* **codex** — declined on purpose (2026-09-24). It is the CLI whose inline
  viewport is the reason the scroll-region case exists, and it is installed on
  neither machine. The rule it motivated is asserted in both directions in
  `conform.rs`, which is stronger than one recording of it. Record it the day it
  is actually used here.
* **Claude Code on Linux** — the `claude` on the Ubuntu's `PATH` is the Windows
  one, reached through `/mnt/c`. A Linux recording of it needs a Linux install.
* **htop** — not installed; `top` covers the same ground.

## How the recordings were made

`crates/wf-daemon/examples/record.rs` made four of the five. It is the daemon's
own path: the same PTY crate, with a `Screen` answering the child while it
runs, so what it captures is what a session would have seen. Without the
answering, a Windows child never gets past its startup cursor query and the
fixture is empty; on unix nothing blocks, but the child still behaves
differently when its questions go unanswered, which is why `vim` and `top` were
re-recorded through it.

**`bash.100x28` is the fifth, and it was made by a tool that is gone.** There
was a second recorder, `scripts/record.py`, for the Ubuntu before it had a Rust
toolchain; `b3aa823` installed one, re-recorded `vim` and `top`, and deleted
the Python. It did not re-record `bash` — the blob is byte-identical to the one
added in `295e26b` — so that fixture is the only one here whose recorder is not
in the tree, and the only one recorded by something that never answered the
child. (bash asks nothing, so nothing in that log is waiting for an answer.) An
earlier version of this file said the Linux fixtures were all re-recorded. They
were not.

Each fixture's `.recipe` carries the command for that fixture. A recording is
made like this:

    cargo run -p wf-daemon --example record -- \
        --out crates/wf-screen/tests/fixtures/bash.100x28.log \
        --cols 100 --rows 28 --for 8000 \
        --send '800:ls --color=always /etc | head -24\r' \
        -- bash --norc --noprofile -i

That block is an example of the shape, **not a record of how `bash.100x28` was
made** — it was written in `b3aa823`, after that fixture, for a re-recording
that never happened, which is why its `--for` and its 800ms appear in the recipe
as `unknown` rather than as evidence.

**The log ends where the watching ends.** A child we stop is sent a hangup, and
a full-screen program answers one by leaving the alternate screen and saying so;
`vim` prints "Caught deadly signal HUP" over the file it was showing. That is
our teardown, not the program, so the recorder takes the log before the kill.
One exception is in the tree: `claude-code.120x30.log` is the recording that
answered T11, taken before that was fixed, so it carries a few bytes of the
CLI's own shutdown at the end. It is kept as it is because it is the evidence.

## Re-recording: by hand, on purpose (T19)

**There is nothing automated here and there should not be.** Three of the five
draw a different screen every time they are recorded — `top`'s numbers and
clock, Claude Code's spinner words, timings, token counts and tips, and
`powershell`'s directory listing — so a script that re-recorded them on a
schedule would trade a stale fixture for a churning one, and a golden that
changes every week is a golden nobody reads. The two that *are* deterministic
(`vim`, and `bash` if its `/etc` has not changed) do not need a schedule either.

So: re-record deliberately, one fixture at a time, when there is a question to
answer — a new version of a CLI, a suspicious diff, a new emulator.

1. Read the fixture's `.recipe`. It has the program, the size, what was typed,
   and any scratch file the recording needs — `bash` and `vim` each want one
   back in `/tmp` first.
2. Check the version you are about to record against the `version` line. If it
   has moved, that is the interesting part, and it belongs in the commit
   message.
3. Paste the recipe's `command` line and run it. It writes to the same `.log`
   path. Where the recipe says a delay is unknown, that line has one chosen for
   it — anything long enough for the previous command to finish drawing does
   the same job.
4. `WORKFLOW_BLESS=1 cargo test -p wf-screen --test conform` to rewrite the
   golden, and **read the diff**. A golden nobody read is a golden that records
   a bug.
5. Update the `.recipe`: the new version, the new date, the delays you actually
   used — they stop being unknown the moment somebody records them — and
   anything the new recording does differently.

## The scroll-region rule is not a fixture

The case that broke nebula — lines scrolled out of a region anchored at the top
of the screen — is a **rule**, not a picture, so it is asserted directly in
`conform.rs` rather than recorded. Both halves of it: a region anchored at the
top puts what leaves it into scrollback, and a region with a top margin does
not, because nothing has left the screen. A golden would freeze one rendering of
that; the assertions survive a change of emulator, which is the only time it
matters.

## Re-blessing

`WORKFLOW_BLESS=1 cargo test -p wf-screen --test conform` rewrites every golden
from what the code draws now. **Read the diff before committing it** — a golden
nobody read is a golden that records a bug.
