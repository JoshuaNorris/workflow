# Conformance fixtures (L1 M1.6)

Recordings of real programs, and the screen each one drew. `../conform.rs` plays
every `.log` back through `Screen` and compares the result with the `.screen`
beside it.

A fixture is named `<what>.<cols>x<rows>.log`. The size is in the name because a
recording replayed at a size it was never made at is a golden of nothing in
particular.

## What is here, and where it came from

| Fixture | Platform | What it is for |
|---|---|---|
| `powershell.120x30` | Windows 11, ConPTY | What a Windows session actually opens with: `CSI 1t`, the startup cursor query, a device-attributes query, focus reporting and win32 input mode, then a coloured `Get-ChildItem` and two `Write-Host` colours. The prompt redraws the command line per keystroke, which is a lot of absolute cursor moves. |
| `claude-code.120x30` | Windows 11, ConPTY | Claude Code v2.1.281, interactively: alternate screen, synchronised output (`?2026`), bracketed paste, SGR mouse reporting for every motion, truecolour throughout, and two whole turns — one answered, one counting to forty. The pane this whole project exists to draw. |
| `vim.100x28` | Ubuntu 24.04 (WSL2) | Alternate screen, a full-height scroll region, `DECRQSS`, `DECRQM`, colour queries, application cursor keys, and a redraw that moves by relative cursor motion rather than absolute. |
| `top.100x28` | the same | A full-screen program on the **primary** screen that repaints in place: reverse video, a line that is rewritten every second, and a hidden cursor. |
| `bash.100x28` | the same | The ordinary case, and the one with the awkward characters: coloured `ls`, 256-colour and truecolour, italic, strikethrough, dim, a wide CJK run, a combining accent, hard tabs, a line long enough to wrap, and scrollback that has scrolled. |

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

One recorder, `crates/wf-daemon/examples/record.rs`, on both platforms. It is
the daemon's own path: the same PTY crate, with a `Screen` answering the child
while it runs, so what it captures is what a session would have seen. Without
the answering, a Windows child never gets past its startup cursor query and the
fixture is empty; on unix nothing blocks, but the child still behaves
differently when its questions go unanswered, which is why the Linux fixtures
were re-recorded through this one in full.

    cargo run -p wf-daemon --example record -- \
        --out crates/wf-screen/tests/fixtures/bash.100x28.log \
        --cols 100 --rows 28 --for 8000 \
        --send '800:ls --color=always /etc | head -24\r' \
        -- bash --norc --noprofile -i

**The log ends where the watching ends.** A child we stop is sent a hangup, and
a full-screen program answers one by leaving the alternate screen and saying so;
`vim` prints "Caught deadly signal HUP" over the file it was showing. That is
our teardown, not the program, so the recorder takes the log before the kill.
One exception is in the tree: `claude-code.120x30.log` is the recording that
answered T11, taken before that was fixed, so it carries a few bytes of the
CLI's own shutdown at the end. It is kept as it is because it is the evidence.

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
