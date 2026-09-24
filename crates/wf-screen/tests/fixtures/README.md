# Conformance fixtures (L1 M1.6)

Recordings of real programs, and the screen each one drew. `../conform.rs` plays
every `.log` back through `Screen` and compares the result with the `.screen`
beside it.

A fixture is named `<what>.<cols>x<rows>.log`. The size is in the name because a
recording replayed at a size it was never made at is a golden of nothing in
particular.

## What is here, and where it came from

| Fixture | Platform | Recorded with | What it is for |
|---|---|---|---|
| `powershell.120x30` | Windows 11, ConPTY | `cargo run -p wf-daemon --example record` | What a Windows session actually opens with: `CSI 1t`, the startup cursor query, a device-attributes query, focus reporting and win32 input mode, then a coloured `Get-ChildItem` and two `Write-Host` colours. The prompt redraws the command line per keystroke, which is a lot of absolute cursor moves. |
| `claude-code.120x30` | Windows 11, ConPTY | the same | Claude Code v2.1.281, interactively: alternate screen, synchronised output (`?2026`), bracketed paste, SGR mouse reporting for every motion, truecolour throughout, and two whole turns — one answered, one counting to forty. The pane this whole project exists to draw. |
| `vim.100x28` | Ubuntu 24.04 (WSL2) | `scripts/record.py` | Alternate screen, a full-height scroll region, `DECRQSS`, colour queries, application cursor keys, and a redraw that moves by relative cursor motion rather than absolute. |
| `top.100x28` | the same | the same | A full-screen program on the **primary** screen that repaints in place: reverse video, a line that is rewritten every second, and a hidden cursor. |
| `bash.100x28` | the same | the same | The ordinary case, and the one with the awkward characters: coloured `ls`, 256-colour and truecolour, italic, strikethrough, dim, a wide CJK run, a combining accent, hard tabs, a line long enough to wrap, and scrollback that has scrolled. |

## What is not here

* **codex** — not installed on either machine. The plan named it; when it is
  installed, record it the same way.
* **Claude Code on Linux** — the `claude` on the Ubuntu's `PATH` is the Windows
  one, reached through `/mnt/c`. A Linux recording of it needs a Linux install.
* **htop** — not installed; `top` covers the same ground.

## How the recordings were made

The recorder that matters is `crates/wf-daemon/examples/record.rs`: the daemon's
own path, with the same PTY crate and a `Screen` answering the child while it
runs, so what it captures is what a session would have seen.

`scripts/record.py` is the same tool for the Ubuntu beside this Windows, which
has no Rust toolchain and is not worth installing one on to take three
recordings. It differs in one way worth knowing when reading a fixture from it:
**it does not answer the child's questions.** Nothing on unix blocks waiting for
a cursor report the way a pseudoconsole does, so `vim.100x28` contains two
unanswered `CSI 6n` queries — the replies line in its golden is what our screen
*would* have sent, which is the part being tested either way.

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
