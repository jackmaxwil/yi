---
name: tree
description: Fork, check and merge uncommitted files from the kernel with rlm.tree
covers: tool:ipython
match_phrases: |
  ask: fork the tree | fork uncommitted files | fork working tree
  ask: copy uncommitted edits | child see uncommitted edits | merge the fork
  ask: merge fork back | check the fork | rlm tree
  ask: several attempts same files | try in a fork | uncommitted work to child
  ask: merge child edits | diff the fork | tree conflict
near_miss: |
  Show the directory tree of the repo.
  Fork the project on GitHub.
  Draw the plan as a tree of steps.
  Merge the pull request to main.
---

# Trees

A `Tree` is a set of files you can copy cheaply, committed or not. Reach for one when the work depends on edits nobody committed, when several attempts should start from the same files, or when you want a verdict on files without leaving your own tree. `isolation='worktree'` remains right for plan documents and for a child whose result should land as commits: that child starts clean at `HEAD`.

| Want | Do |
|---|---|
| A child that sees your uncommitted edits | `f = await rlm.tree().fork("fix")`, then `h = await rlm.run(brief, tree=f)` |
| Its files back, as edits, no commit | `await rlm.tree().merge(f)` |
| A verdict on a tree | `c = await f.check("cargo test -p x")`, then read `c.state` |
| The project's own gate on a tree | `c = await f.check()` runs `check.gate` from the config under `check.gateBudgetS` |
| Where a red check failed | `c.rows`, each a `{path, line, text}` read from the output |
| Proof that new tests need the change | `b = await f.both("pytest tests/test_new.py", ["tests/test_new.py"])`, then `b.proven` |
| Proof that a name is gone | `a = await f.absent(["old_name"], skip=["docs/changes"])`: green, or `a.rows` |
| A fork that cleans up after itself | `async with await f.fork() as probe:` discards `probe` at the block's end |
| To go back | `t = await f.head()` before, `await f.rewind(t)` after |
| What a child changed, with no kernel | `read("tree://fix/")` |
| Gitignored files in the fork | `carry=[".env"]` on `fork`, or list them in `.worktreeinclude` |

## How calls combine

Best of N: fork once per attempt, give each to a child, `check` each, merge the first green tree and `discard` the rest. A seen-red run: fork the fixed tree, `rewind(paths=[fix])` to the unfixed files, and `check` there, with your own work intact. Relay: `t.fork(at=id)` from a `head()` an earlier step noted.

`f.diff()` carries `would_conflict`, the paths a merge into this session would stop on. Ask before spending a long check on a tree that cannot land.

`both` forks the tree, takes the fork back to where the tree was cut, brings only the paths you name forward, and runs the command there and on the tree. `proven` is red there and green here. A test that passes without the change proves nothing, and `b.before` says so; a test file you forgot to name is missing from the probe and reads red for the wrong reason, so name every path the command needs.

## When it goes wrong

- `check()` says no gate is configured. `check.gate` is unset: pass the command, or set the key to the one command that judges this project (`{"check": {"gate": "make check", "gateBudgetS": 1800}}`). The budget is seconds; without it the gate gets the 600 a named check gets.
- A red check has one row with no `path`. Nothing in the output named a place; `text` is the output's tail.

- `merge` says `merged 1 of 2`. A tree that conflicted moved nothing. Read both sides with `diff(path=...)`, change one, merge again.
- `check` answers `state: running`. It is still going in a warm directory or waiting for one. The same call with the same command reads that run, and a cell's abort does not end it.
- `check` answers `state: abstain`. That is no verdict on the work: `why` names the budget, queue or sandbox that stopped it. Do not read it as red.
- `would_conflict` is `None`. The trial failed, so nothing is known. It does not mean clean.
- `rlm.merge_worktree` refuses a child on a forked tree. A commit would claim your uncommitted edits as the child's, so merge by tree.
- A fork from before the session was closed and resumed is still there by name. One from before Yi itself stopped is not: its edits were committed to its branch then, so look in `git log --all`.
- `f.bash(cmd)` has loopback only. A command that needs the network belongs in a child's own bash, or in `bash()` in your own tree.
