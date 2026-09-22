# paste-probe

The M3.4 spike: does pasting several lines arrive as **one paste** or as **typing**, in each
terminal we support, under the library the app uses today (crossterm) and under the named
alternative (termina)?

A standalone crate with its own workspace, so termina never enters the app's dependency graph.

## Run it

From this directory, in each of Windows Terminal, VS Code's terminal and a plain conhost window
(Win+R → `conhost.exe`, then `cd` here):

```
cargo run -q --bin crossterm
cargo run -q --bin termina
```

Each one asks you to paste two or three lines, then press Ctrl+Q. The last line it prints is the
verdict: `REAL PASTE` or `NO PASTE`.

## What the automated run already showed (2026-09-22)

Both probes were driven under a ConPTY host that sends a paste the way Windows Terminal and
VS Code's terminal do, which is to wrap it in bracketed-paste markers when the program asks for
them:

| Library | Result |
|---|---|
| crossterm 0.29 | `NO PASTE`: 28 key events, including 2 Enters. ConPTY stripped the markers and fed typing. |
| termina 0.4 | `REAL PASTE`: one paste event, all three lines intact. |

A standalone conhost window is not a ConPTY host, so Josh tried it by hand the same day:

| Library | Result |
|---|---|
| crossterm 0.29 | `NO PASTE`: typing, and every pasted newline arrived as Ctrl+Enter. |
| termina 0.4 | `REAL PASTE`: one paste event, all three lines intact. |

**Outcome:** the app moved to termina at M3.4. The probe stays so the result can be re-checked on
a new terminal, or when termina or its ratatui backend moves a version.
