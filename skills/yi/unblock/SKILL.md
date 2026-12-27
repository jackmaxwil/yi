---
name: unblock
description: >
  Sort a blocker before handing it to the user: a decision that is theirs,
  a step only their hands can take, a fault outside the task, or Yi's own
  behaviour. Use when you are about to block a todo on the user, when a
  tool refuses you in every mode, or when a check you did not break is red.
  Do NOT use to get past a refusal; a refusal is evidence, not an obstacle.
match_phrases: |
  ask: work around blocker | what is blocking progress | figure out blocker
  ask: todo is blocked | unblock yourself | clear blockers
  ask: clear all blockers | get unstuck | you got stuck | tool refused
  ask: keeps refusing | permission denied everywhere | red check not mine
  ask: check you did not break | same error again | need my input
near_miss: |
  Block this user on the site.
  Add a code block to the README.
  The road is blocked, leave earlier.
  Which issues carry the blocked label?
---

# unblock

blocker → quote its line → which of four → that row's move → keep working the rest

A todo blocked on the user costs them a context switch. Most blockers are not
theirs to clear. Quote the line that stopped you (the refusal, the failing
check, the missing answer), then find its row. One blocker, one row.

| The blocker is | Move |
|---|---|
| A decision only the user can make: a trade-off, a preference, something that cannot be taken back | Ask one plain question, with the option you recommend first. Block on user. |
| The user's hands: a login, a second factor, a click in an app you cannot reach, a payment | Do everything before it. Hand over one action they cannot get wrong. Block on user. |
| A fault outside the task: a check red on the base branch, a broken tool, a dead service, a stale lock | Somebody may have it already. See "A fault outside the task". |
| Yi's own behaviour: a refusal, limit, kill or crash from Yi's tools that neither the task nor the code explains | A bug in Yi. See "Yi's own behaviour". |

A refusal is never the thing to fix. "denied in every mode" says the call was
wrong for this machine; ask what made the call necessary and fix that.

## A fault outside the task

1. Search before asking. Open pull requests and issues on this repository's
   forge, by the failing check's name or the error's own words; `git log` on
   the base branch for a fix that already landed and is one merge away.
2. Found: block the todo `on external` with the pull request or issue in the
   note, and work the parts that do not need it. Do not open a second one.
3. Not found, and the fix is small and yours to make: make it in its own
   change, off the base branch, never inside the task's change. Open it as a
   draft pull request, then block `on external` naming it. A draft is the one
   thing you put up without being asked; you never mark it ready or merge it.
4. Not found, and not yours to fix (someone else's service, a decision
   hiding inside it): that is one of the first two rows. Ask.

A leftover git lock is this row when a killed command left it:
`yi lanes unlock` removes it once no git holds it, and says who does otherwise.
Never `rm` under `.git`.

## Yi's own behaviour

The test: the line you quoted came from Yi (its wall, its time limit, its
kill, a tool's own error), and reading the task and the code does not explain
why it had to happen.

- Your prompt has a `Yi source:` line: read `yi://skills/self-repair`.
- It has none: you cannot fix Yi from here. Write the finding where a later
  round will read it, one line appended to `~/.yi/refine/queue.jsonl`:
  `{"patch": "", "target": "<what Yi should do instead, one line>", "quote": "<the line that stopped you>", "entry": "history://self/<id>"}`.
  Then ask the user for the one thing that clears it now, and say in the same
  message that this is a fault in Yi and has been recorded.

## Recover

| You see | Do |
|---|---|
| You cannot tell which row it is | It is the first row whose test you can quote evidence for. No evidence for any: read more before blocking. |
| The search needs a forge you cannot reach | Say so in the note, then treat it as not found. |
| The same blocker a second time in one session | The first move did not fix the cause. Go back to the quote; do not repeat the move. |
| The queue file already holds 64 rows | Write none; say so in the reply. |
