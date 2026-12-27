---
name: pr-review
description: >
  Review the open draft PRs on this repository's forge in rounds, and fix what a round
  confirms when the owner has turned the fixer on. Use when a todo from the forge's
  `/pulls` channel wakes you ("N message(s) from forgejo://…/pulls"), or when asked to
  review, re-review or sweep PRs. Do NOT merge anything, and do NOT edit the probe files
  under this skill to make a round pass.
within: scripts/forge_pr.py
match_phrases: |
  ask: review the pr | review pr | review prs | review pull request
  ask: check pr review | check the pr | fix pr findings | fix review findings
  ask: review and fix | adversarially review pr | run reviews and fixes
  ask: review open prs | review draft prs | sweep the prs | re-review
  ask: another review round | intake prs | review every open pull request
  ask: check my pull request | review our open prs
near_miss: |
  Merge that PR once it is green.
  Open a PR for this change.
  Summarize what the last 50 PRs did.
  Write the PR body.
---

# Reviewing drafts in rounds

A draft PR (`WIP: ` title) leaves draft after a review round on its head that is not
blocked. Each round is one comment whose first line is `<!-- yi-round N -->`; the repository's
`scripts/pr_review.py` writes it (D319). The probes it runs are the files in `probes/` beside this
skill: one question each, a brief, a severity scale, and `when` rules the code evaluates.

## When the forge channel wakes you

Run one sweep from the repository root and report what it printed:

```bash
just pr sweep
```

The sweep reviews every open draft whose head no round has read whole, finishes a lens a round lost, reads once
a ready head whose own review job failed and left no round or void (never while the spent-key alarm is open),
and skips the rest, so a repeated or late message does nothing. It never merges. A blocked round is the autofixer's
(`just pr autofix N`), which the `autofix` workflow runs every 15 minutes.

## By hand

- `just pr review N` posts one round; `--dry-run` prints it instead; `--again` goes past the retry
  cap of a head whose rounds lost a lens, and reads only that lens. A head a round read whole is
  never read again, clean or blocked: push a fix.
- `just pr autofix N` answers the last round's findings, or a conflict, on the PR branch now;
  `just pr spend` totals what the bots spent, from their comments' meta lines.
- `just pr ready N` lists what a draft still owes.

## Subscribing a reviewer session

In a session that should keep reviewing, from its kernel:

```python
await rlm.subscribe(
    "forgejo://git.example.invalid/apex/yi/pulls?every=60s",
    create={"label": "review the drafts whose head moved", "note": "Run `just pr sweep` (skill pr-review)."},
    filter="draft=true",
)
```

Each head carries `thread: pr-<n>` and `actor: <login>`. A push to a PR whose review todo is still
open joins that todo instead of waiting behind it, and `filter="draft=true&actor=jack|claude"` keeps
strangers' PRs from starting a round.

The review model is whatever `YI_REVIEW_MODEL` names, else the configured primary, of any family.
