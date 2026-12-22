---
name: send-file
description: Send a file or folder from this machine to another of Josh's machines (the desktop, studio-box-1, studio-box-2, merger-box) and say where it landed. Use when he says "/send-file", "send this file to studio-box-2", "put this on the desktop", "copy that to the other box", "transfer this to merger-box", "get X from studio-box-1", or otherwise wants a file moved between his machines.
allowed-tools: Bash({exe} send:*)
---

<!-- Written by Workflow (`wf-daemon skill`) each time it is updated. Change it there: crates/wf-daemon/src/carry/skill.md -->

# Send a file to another machine

For a password, key or other secret, use the `send-secret` skill instead.

One command does all of it, from any machine. Run it with Bash:

```
"{exe}" send "<file or folder>" <machine>
```

- **Machines:** `desktop`, or a box by its name, such as `studio-box-2`. A wrong name is answered
  with the right ones. If he did not say which machine, ask.
- **Where it lands:** the same place in the same project if that machine has the project, otherwise
  its Downloads folder. If he named a place, add `--to "<where>"`. Keep the quotes: `~` has to mean
  that machine's home folder, not this one's. A path ending in `/` means "into this folder".
- **Fetching** from another machine works from the desktop only: add `--from <machine>`, and give the
  path as it is there.

A folder goes with everything in it, build output included. If it has a large folder he will not want,
such as `node_modules`, say so before sending.

## What the exit code means

| code | do this |
|---|---|
| 0 | Tell him the machine and the full path it printed. |
| 6 | Something different is already there, and nothing was changed. Show him the paths and **ask** before running it again with `--replace`. Never add `--replace` on your own. |
| 7 | He was asked on the desktop's screen, because the file is private, and said no. Do not ask again or send it another way. |
| 5 | It is waiting or still on its way. Tell him what it printed. It needs nothing more; the `--check` command it printed says later what came of it. |
| 1 or 2 | It did not go. Tell him the reason it printed. |

Do not fall back to `scp` or another route when it fails: the reason is usually something he should
know about.
