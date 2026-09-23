# subagent-probe

The M4 spike, and the one the overview asked for before M4.2 was written:

> The live payload carries `"background_tasks":[]`. If that enumerates live subagents, we can gate
> "turn finished" on the payload itself and delete roughly 400 lines of subagent-tracking. Half a
> day to find out.

It listens on loopback, prints every hook POST Claude Code sends it, and appends them to a file.
No dependencies — a blocking listener, a thread per connection, and enough HTTP to read a
`Content-Length` body and answer `200`.

## Run it

```
cargo run -q -- hooks.log
```

It prints the port it took. Point a session's hooks at it and drive that session:

```
claude -p "<a prompt that spawns subagents>" --settings <a settings file with http hooks> \
       --session-id <a uuid you minted>
```

`captured.log` is the run of 2026-09-23 that settled the question, kept verbatim.

## What it found — 2026-09-23, Claude Code 2.1.278, Windows 11

**1. `background_tasks` is empty, always. The cheap gate does not exist.**

The first `Stop` of the run arrived with `"background_tasks":[]` and
`"last_assistant_message":"Two subagents launched and running in the background. I'll wait for
their completions…"`. The field is not a list of live subagents, and a status machine that
believed it would have gone green mid-flight. This was the single highest-value unknown in
Layer 4 and the answer is no.

**2. `SubagentStart` and `SubagentStop` are HTTP hooks, and they carry an `agent_id`.**

Which makes the gate about twenty lines anyway, and a *better* twenty than the payload would have
given us:

```
SubagentStart {"agent_id":"a558341b1cd8bc362","agent_type":"general-purpose", …}
SubagentStop  {"agent_id":"a558341b1cd8bc362","agent_type":"general-purpose",
               "agent_transcript_path":"…", …}
```

Hold a set of live ids per session: `SubagentStart` inserts, `SubagentStop` removes, and a `Stop`
arriving while the set is non-empty is held rather than believed. Nebula spends ~400 lines here
because it is reconstructing the set from one side of it; we are handed both sides.

**3. A subagent finishing comes back as a `UserPromptSubmit` nobody typed.**

```
UserPromptSubmit {"prompt":"<task-notification>\n<task-id>a558341b1cd8bc362</task-id>…"}
```

Two consequences. Treating `UserPromptSubmit` as "the session is working again" stays correct —
it is. Naming a session from a prompt is only correct for the *first* one, or rows start calling
themselves `<task-notification>`.

**4. Every turn carries a `prompt_id`, and a `Stop` names the turn it ends.**

Three prompts in this run, three `prompt_id`s, and each `Stop` carried the id of the turn that
ended. Free correlation if a late event ever needs to be matched to a turn rather than to a
session.

**5. `permission_mode` rides along on nearly every payload** (`"default"` here). The app can show
how freely a session is allowed to act without asking anyone.

**6. The Windows launcher trap from the plan, confirmed the hard way.** The first attempt to run
this spike died with `'C:\Program' is not recognized as an internal or external command` — a
`.cmd` shim, a space in `Program Files`, and a shell in between. Layer 4 resolves an absolute path
and hands over a real argv precisely so that this never happens to the daemon.

**Not answered here:** whether pressing Esc mid-turn is visible at all (no hook fires; the plan's
answer is OSC 9;4 from the emulator), and what `StopFailure` / `Notification` / `PermissionRequest`
look like live — none fired in a headless run with no permission prompts.
