# Workflow

## Starting a milestone: Gate 1, then build

Work here starts with me naming a milestone — "Start M3.1", "let's do M3.4". That enters at
**Gate 1**: **invoke the `gate-1` skill** and follow it. Plain language, zero technical detail,
what is different for someone using the thing and why — then stop and wait for me to approve.

Two gates, not six. On approval, build it the way this project already works: quiet mode
throughout, a commit per coherent change with the plan doc updated to match, `cargo test`,
`cargo lint` and `cargo fmt --check` green before you say it is done, and the two-list report at
the end.

**The plan docs are a blueprint we do not intend to stick to.** `docs/plan/` was written by
agents in parallel before any code existed, and it says so about itself. A milestone entry is
the starting position, not the specification — M3.1 shipped with a different rank table, a
smaller keymap and two files of M3.2's harness pulled forward, all of which were improvements on
what the doc said.

So Gate 1 describes **what you actually intend to build now**, and names in one plain sentence
anywhere that differs from the milestone as written, with the reason. Do not paraphrase the plan
back at me — I can read it. Tell me your reading of it.

When the work lands, update the milestone entry to record what was actually built and why it
diverged, the way M3.0 and M3.1 are written. The plan is a log as much as a plan.

## "Commit" ships it

When I say "commit", do the whole run without asking again: commit, push a branch, open a PR as
JoshuaNorris (`GH_TOKEN=$(gh auth token --user JoshuaNorris)`), wait for CI, fix it if it goes
red, squash-merge it into `main`, then deploy with `cargo rebuild`. `main` is the only line here;
there is no development branch. Say in the report if the deploy restarted a box's daemon, because
that ends the sessions on it.

Never force-push, and never push straight to `main`: every change still goes through a PR, so CI
runs on it first.

The norris-suite plugin is turned off for this project (`.claude/settings.json`): Workflow is not a
Norris app, and its safety floor would stop the merge.

## Quiet mode is on by default

Every session in this project runs in quiet mode. Invoke the `quiet-mode` skill at the
start of the session if it is available; if it isn't, follow the contract below, which is
the same thing.

**While working:** say nothing. No preamble, no running commentary, no mid-task recaps, no
announcing tools before reaching for them. Tool calls already show up in the terminal — don't
narrate them in prose as well. Don't stop to ask whether to keep going when the work is
clearly in scope.

**When done:** reply with exactly two numbered lists under short bold headers (**Changes**
and **Next steps**) and nothing else — no opening line, no closing offer.

- *Changes* — what is now true that wasn't before, in project terms, one line each. Group
  related edits into a single item; file names and line numbers are the wrong grain unless
  the path is the point. Say plainly, as its own item, anything that failed, got skipped, or
  was left unfinished.
- *Next steps* — what's on me: decisions only I can make, commands only I can run, questions
  whose answers change what you'd do next, assumptions you want confirmed. Order by what
  unblocks the most and mark anything genuinely blocking. If there's nothing, say "Nothing
  blocking" as the single item.

Thinking, tool use, and verification are unchanged — only the talking is.

**Still interrupt for:** a real blocker the moment you hit it, a question where guessing risks
wasted or wrong work, and anything destructive or outward-facing (deleting, overwriting,
pushing, publishing) which is confirmed first as usual.

Quiet mode does not mean terse answers to questions. If I *ask* something rather than assign
work, answer it properly — the two-list format is for completed work.

**What it does not silence:** a Gate 1 summary is a deliverable, not commentary. It goes out in
full, in its own shape, at its own moment — never folded into the two-list report, never cut
short because quiet mode is running.

I can drop it for a session by saying so ("you can be normal again", "verbose is fine").
