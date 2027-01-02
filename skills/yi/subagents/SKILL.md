---
name: subagents
description: Brief, wait for, continue and combine child agents. Use before the first `rlm.run` of a task, when a child failed, stopped or was interrupted and its work should carry on, when a brief came back thin, or when a child needs a limit or another machine.
match_phrases: |
  ask: brief a subagent | write the child's brief | the brief came back thin
  ask: the subagent failed | my subagent stopped | the subagent got interrupted
  ask: resume the subagent | follow up with the subagent | send the child a follow-up
  ask: wait for the subagents | combine the subagent results | which role should the child have
  ask: give the child more time | extend the child's deadline | run a child on another machine
near_miss: |
  Why do subagents show the same name?
  My child starts school on Monday.
  Write a design brief for the new logo.
  Kill the child process when the server shuts down.
  The role column is missing from the table.
---

# Subagents

`h = await rlm.run(brief, name="porter", role="root")`, then `await h.result()`; `await rlm.send("porter", text, followup=True)` starts its next turn.

A child is a session. It keeps its transcript, its files and its name after its run ends, however that run ended, so the next thing you want from it is a message, not a new child.

## Which role

| The work | Role |
|---|---|
| A question over text you can name | none: a bare call is a reader; `rlm.ask` waits for the answer |
| One change in files you can name | `role="worker"` |
| A change that needs a kernel, a plan or its own children | `role="root"` |
| An area too big for you to brief | `role="supervisor"` (`yi://skills/supervisor`) |

## The brief

A child sees its brief and nothing else of this conversation. Four lines make a good one:

1. The outcome, as something you could check.
2. What it may touch, and what it must leave alone.
3. What you already know: the addresses you read as `partition`, the values you computed as `context_keys`.
4. The shape of the answer you will use: `schema={…}`, for any child but one on another machine or one with a `check`. Its last reply is checked against it, and one that misses gets a repair turn before you are told it ended.

`description="Port the panes"` is the child in three to six words. It is the row you and the person read while it runs, and its name when you give no `name`. The description, the role, the brief and the schema are the whole request: write all four for any child you may want to continue.

## Running several

- A reader runs in your tree with no worktree and cannot write. Ask for findings shaped
  `{path, line, claim, evidence}`, `evidence` being the quoted line: one without a citation is
  dropped at the schema, not argued with.
- Children that differ only in what they read are one brief: put what varies in `partition`.
- A todo lifted into the plan is started, finished and accepted or refused by the engine; its notice
  quotes the checks that passed.
- `await rlm.wait(120)` returns `counts` and the `states` that moved.
- A child sits one level deep unless the config raises it; a supervisor gets one level under it.

## When a child ends badly

The notice, `result()` and `status()` all end in the same `next:` line. Make that call. It is chosen from how the run ended:

| How it ended | What carries on |
|---|---|
| the connection dropped, or the run just stopped | a follow-up: `'carry on'` is enough, it has read everything it had read. Yi has already tried this once by itself after a dropped connection |
| you interrupted or cancelled it, or it sent you a `failure` | a follow-up holding your correction |
| its replies kept reaching the output limit | a follow-up asking for the first part only |
| no credential, or a quota spent | the same follow-up once that route answers, or a new child on another model; another provider is the person's call |
| the provider refused the request itself | a new child: the same request is refused again |
| its transcript could not be saved | a follow-up: it reads on from what was saved |
| its deadline or tokens ran out | a follow-up with `deadline_s=` or `tokens=`, drawn from your own |
| you deleted it, or Yi was restarted under it | the same follow-up: it is built again from its transcript |
| it ran on another machine | a new child: this one takes no follow-up |

A child that is built again keeps its role, tools, walls and model, and its checkout: work it had committed or left there is in it. After you merged that work, or discarded it, the checkout is cut from your own `HEAD`. Its kernel variables may be gone.

Start a new child instead of a follow-up when the brief itself was wrong, when what the child has read is now misleading, or when the work needs another role or model. Give it the old one's findings: `partition=["history://porter/tail/20"]`.

- `stuck` in `status()` is a child still running. Read `history://<name>/tail/20`, `await rlm.interrupt(name)`, then follow up with one line that names what it missed.
- Never finish a child's work inside its own worktree: follow up, or merge what it has and carry on in yours.
- A child holds its place until `rlm.delete_subagent(name)`. Delete one whose work you have taken; keep one you may ask again.

## Its deadline

`rlm.run` draws `deadline_s` from this session's clock. Omitted, the child inherits this
session's remaining time less 30 s kept for cleanup, and an inherited window under 60 s is
refused with both numbers. An explicit `deadline_s` may be shorter. With no parent deadline and
no `deadline_s` the child has no deadline. The 30 s `revoke` and `parent_close` value is stop
grace, not a work deadline. A child at its deadline gets a protected final-answer turn and is
then hard-stopped as failed with class `deadline`. Extend a live local child with
`await rlm.extend(name, by_s=...)` within this session's remaining clock; a remote child
refuses it.

## What its brief report says

When a child ends, its finish notice and the `brief` key of its `result` say what the child's own
calls show about the brief you wrote:

```text
Its brief: 412 bytes sent; it pulled 48112 bytes of tool results.
It looked up 3 files itself:
  src/retry.rs: you already held L40-90
  scripts/check.sh: 4 of your children looked it up
  src/lib.rs
Missing, in its words: "the caller of select_parts"
```

| The line | What it says about the brief | In the next brief |
|---|---|---|
| few bytes sent, many pulled | the child gathered what you could have named | pass the files it looked up as `partition` URLs |
| `you already held L40-90` | you had read those lines and it fetched them again | `partition=["local://src/retry.rs#L40-90"]` |
| `4 of your children looked it up` | every sibling paid for the same file | put it in each sibling's partition, or state its one fact in the prompt |
| `2 cut rows in it` beside few bytes pulled | the brief hit its 65,536-byte cap and the child needed little of it | pass line ranges, not whole files |
| `Missing, in its words` | what the reader needed and was not given | add it and ask again |

Only a read that names its lines is judged: `read` with `ranges` or `offset`, `sed -n A,Bp`, an
unpiped `cat`. A search over a file is listed and never called held. Held means your own uncut
read, made before the spawn, of a file unchanged since. A reader's `Missing:` line is its last
line; give its schema a `missing` string property to get it as data. The list shows 12 files;
`read history://<name>` has every call.

## On another machine

`rlm.run(brief, role="root", host="build-box")` runs a whole child (loop, kernel, tools) on that
machine, dialed as `ssh build-box yi acp ...` from this one. Reach for it when the work needs that
machine's toolchain, hardware or network. The host is a name from `~/.ssh/config` or
`user@machine`; the child works at this session's checkout path there and calls its model with
that machine's own login. Its lease and this session's scope travel as launch flags and hold even
if this session dies, and its result, status and asks reach you as any child's do.

- A failure quotes ssh's own words. Batch mode never prompts, so a missing key or an unknown host
  key is the person's to set up: tell them, never work around it.
- The link is kept alive while the child works. Cut with no goodbye (a lost network, a closed lid),
  the child ends itself there within 15 minutes and stops being billed; what it had sent is here.
- Its branch stays on that machine, so `merge_worktree` has nothing here to merge.
