---
name: upstream-sync
description: "Show what has changed in upstream nebula (AgentSystemLabs/nebula) since this fork last looked, explain each change in plain language, and offer to port each one over or skip it. Use when the user says \"check upstream\", \"what's new in nebula\", \"any upstream changes\", \"sync with nebula\", \"pull in upstream\", \"port upstream changes\", \"/upstream-sync\", or asks whether this fork is behind."
user-invocable: true
---

This repo is a squashed fork of [AgentSystemLabs/nebula](https://github.com/AgentSystemLabs/nebula).
Its history is unrelated to upstream's, so `git merge upstream/main` is never the answer —
changes come across one commit at a time, by choice, via `git cherry-pick`.

The ledger `.upstream-sync` at the repo root records what has already been decided. **Never show the
user a commit that is already recorded there**, and always write back a record for every commit they
rule on. That file is the whole point: it is what makes the second run of this skill short.

## 1. Refresh and read the ledger

```bash
git fetch upstream --tags --prune
BASE=$(awk '$1=="baseline"{print $2}' .upstream-sync | tail -1)
git log --oneline "$BASE"..upstream/main
```

If `git log` prints nothing, say "up to date with upstream `<short sha>` (`<tag>`)" in one line and stop.
Do not create a branch, do not ask questions, do not write to the ledger.

Build the set of commits to review: everything in `$BASE..upstream/main`, minus every sha already
recorded as `ported`, `skipped` or `adapted`.

```bash
awk '$1=="ported"||$1=="skipped"||$1=="adapted"{print $2}' .upstream-sync
```

## 2. Understand the changes before describing them

Do not paraphrase commit subjects. Upstream writes long, feature-shaped subject lines that hide what
actually moved. For each commit — or each cluster of commits that clearly belong to one feature —
read the real diff:

```bash
git show --stat <sha>
git show <sha> -- crates/          # the code, not the docs
```

Group the review by release tag where the range spans one, since `v*` tags are how upstream ships:

```bash
git tag --contains <sha> --sort=-v:refname | head -1
```

Pay attention to three things the user cares about more than the feature itself:

- **Does it touch files this fork has customized?** Check with
  `git log --oneline origin/main -- <path>` — if this fork has commits on that path beyond the initial
  import, a cherry-pick will conflict, and the user should know that *before* choosing.
- **Is it macOS/Linux-only?** This fork is developed on Windows. Anything touching unix sockets, PTY
  handling, `install.sh` or signal handling is worth a flag.
- **Is it a release-plumbing commit?** `Release vX.Y.Z` version bumps and CI changes are usually noise
  for a private fork. Recommend skipping them and say why.

## 3. Present the changes

Write a compact review the user can rule on without opening GitHub. One block per change:

```
### <short sha> — <plain-language summary, not the commit subject>
<one or two sentences: what it actually does and why it exists>
Touches: <crate/area>  ·  <N files, +X/-Y>
Conflict risk: none | low | HIGH — this fork has changed <path>
```

Order them most-useful-first, not chronologically. Put release/CI noise in a single collapsed line at
the bottom rather than giving each its own block.

## 4. Ask, per change

Use the `AskUserQuestion` tool, not a prose question. Offer at most four groups at a time; if there are
more than four changes, batch them — the user should never face a wall of twelve questions.

Good option shapes: **Port it**, **Skip it**, **Port but let me review the diff first**,
**Take the idea, reimplement it by hand** (→ records as `adapted`).

If every change in a batch is low-risk and none touch customized files, it is fine to offer a single
"port all of these" option alongside the per-change choices.

## 5. Port what they chose

Work on a branch, never directly on `main`:

```bash
git switch -c upstream/<short-description>
git cherry-pick <sha> [<sha> ...]        # oldest first
```

On a conflict: stop, do not `--abort` reflexively. Show the user the conflicting hunk, resolve it in
favour of *this fork's* customization unless they say otherwise, then `git add` and
`git cherry-pick --continue`. If a commit turns out to be genuinely incompatible with this fork,
`git cherry-pick --skip` it and record it as `skipped` with the reason.

Then verify the tree still builds before offering to merge:

```bash
cargo check --workspace
```

If `cargo` is not available on this machine, say so plainly rather than claiming the port is verified.

## 6. Write the ledger back

Every reviewed commit gets a line, including the ones that were skipped — that is what stops the next
run from re-asking. Append records, then move the baseline **only** if every commit up to that point
has been ruled on:

```bash
today=$(date +%Y-%m-%d)
printf 'ported  %s %s\n' "$(git rev-parse <sha>)" "$today" >> .upstream-sync
```

Commit the ledger together with the port so the decision and the code land as one change:

```
Port <summary> from upstream nebula

Cherry-picked <shas> from AgentSystemLabs/nebula.
<what was adapted, and any conflict resolved in this fork's favour>
```

If the user skipped everything, still commit the ledger on its own — the "we looked and said no" record
is worth keeping.

## 7. Close out

Tell the user, in a few lines: what was ported, what was skipped, whether the tree still builds, and
what the new baseline is. If anything was left undecided, say which commits and that they will come
back on the next run.
