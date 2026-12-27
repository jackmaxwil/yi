---
name: supervisor
description: Hand one whole area of heavy work to a supervisor child that reads, plans and delegates
match_phrases: |
  ask: use subagents to execute | spawn subagents | launch subagents
  ask: run subagents | ask subagent to review | have subagent help
  ask: use subagent to critique | orchestrate subagents
  ask: delegate to subagents | fan out subagents | subagents in parallel
  ask: run in parallel | supervisor child | act as supervisor
  ask: split work across agents | take over fully | hand off the whole area
near_miss: |
  Why do subagents show the same name?
  Click a subagent row to open its transcript.
  My supervisor at work wants a report.
  The subagent deadline is too short.
---

# Supervisors

`h = await rlm.run(brief, role="supervisor", partition=[urls], tokens=400_000, deadline_s=1800)`, with `schema=` to have its one answer checked

A supervisor is a child that reads one area, writes the split as plan rows and lets Yi run them. Its tools are `read`, `grep` and `plan`: it cannot edit a file, and a command runs only as a row's check, so every change is made by a row's child with a narrow brief. It answers once, with one object:

`{"outcome": "...", "evidence": ["<address>"], "warnings": ["..."], "not_done": ["..."]}`

## When to reach for one

| The work | Do |
|---|---|
| One file, one check, or a chain of steps | yourself |
| A few areas you have read well enough to brief | readers and workers of your own, or plan rows |
| More areas than you can read well enough to brief | one supervisor per large area |

Yi counts the different briefs you have in flight and says so in the reply to the spawn that puts a fifth one there (`family.split`, 4): `[5 different briefs in flight, past family.split 4: a supervisor can take one area …]`. It is a notice, never a refusal. Two children share a brief when their role, tools, schema and prompt text match, so put what varies in the `partition` and same-rule children count once.

It is for heavy, large-scale work, and the decision is yours. A supervisor costs a session that reads before it delegates; work you can already brief gains nothing from it. Forty files under one rule are one brief with forty partitions, not a reason for a supervisor.

## The brief

Say what the area is, what must be true when it is done, and which check judges it. Put the user's own words in the `partition` as `user://<n>`, never your paraphrase. `tokens` and `deadline_s` are its lease, and its rows' children draw on it. Omitted `deadline_s` inherits your remaining clock less 30 s cleanup, with a 60 s minimum. No parent deadline and no `deadline_s` means no deadline. Extend a live local child with `await rlm.extend(name, by_s=...)` within your remaining clock.

## What comes back

- Its `result` is the one object. `evidence` holds addresses: open the ones your answer depends on.
- A row's red command does not fail the row under a supervisor: the result arrives with `warning: its check is red: …` and the command's output, and rows after it still start. A critical contract item still fails its row, and a `check` on a child of your own still withholds its result while red.
- `warnings` are what it could not clear. A row no command judged stays open with its product's address: the supervisor reads it and reports it, and only the user's answer closes such a row, so nothing after it runs when nobody is there. Ask for a `command` on every row another row waits on.
- Its finish carries a brief report like any child's: what it looked up itself is what your next brief to it should carry.
- Its rows' children live under it: `read("history://<supervisor>")` for its transcript, and its plan at the `plan://` address its answer names.

## When it goes wrong

- `a supervisor here would sit at depth 2 of 2 and could spawn nothing`: you are a supervisor's child, or a supervisor yourself. Hand the rows to readers and workers; `rlm.maxDepth` (1 to 3) is the owner's setting, not yours.
- `a supervisor's tools are read, grep and plan; drop tools`, and the same for `fork`, `isolation` and `check`: a supervisor takes a `partition` and puts checks on its rows.
- Deleting a supervisor stops its rows' children with it; what they had written stays.
- It answers with `not_done` full and no rows run: the area was too small or the brief too vague to cut. Brief the work yourself.
- Its row needs a file another supervisor's row produced: name that row's product address in the brief; there are no messages between two supervisors.
