---
name: recipes
description: Find a breaking commit or untested change in one kernel call
covers: tool:ipython
---

# Recipes

A recipe is a loop the kernel runs for you: it forks, checks and throws the fork away, and hands back rows. You make one `ipython` call and read a few lines. Nothing here touches your files or merges anything.

```text
await yi.recipes.bisect(check, good)            -> commit, subject, changed, why, checks
await yi.recipes.refute(tree, check, paths=None) -> unnoticed, untried, tried, summary
```

`check` is a shell command whose exit is the verdict, as in `t.check(cmd)`. Keep it narrow: one test, one package. It runs once per step.

| You have | Call | Read |
|---|---|---|
| A test that passed at a commit you can name and fails now | `b = await yi.recipes.bisect("cargo test -p x name", good="1a2b3c4")` | `b.commit`, `b.subject`, `b.changed` |
| A change with tests, and a doubt the tests would notice it breaking | `r = await yi.recipes.refute(fork, "cargo test -p x")` | `r.unnoticed`, each a `{path, line, hunk}` |

## How calls combine

`bisect` then read: the commit it names is where to look, and `b.changed` is the list of files to open first. `refute` wants a tree that holds the change: `f = await rlm.tree().fork("change")` copies your uncommitted edits, and a child's tree is `h.tree`. Run it before you call a change tested. A hunk in `unnoticed` is code that can be taken back out with every test still green, so either a test is missing or the hunk is.

`refute` takes one hunk out at a time and skips test files, Markdown and hunks that add a test. `paths=["crates/x/"]` keeps it to what you changed on purpose.

## When it goes wrong

- `b.commit` is `None` and `b.why` says the check passes at the head commit. No commit broke it: the break is in files nobody committed. Run `refute`, or read `rlm.tree().diff()`.
- `b.why` says `good` is not a good commit. The check fails there too. Pick an older commit, or the check never passed.
- `b.why` or an `untried` row says the check could not be judged. That is `abstain`, not red: the reason names a budget, a queue or a sandbox. Fix that and call again.
- `bisect` raises on `merge-base --is-ancestor`. `good` is not in this branch's history.
- `r.summary` says the check is red on the change as it stands. Undoing hunks proves nothing until the change passes its own check.
- `r.untried` has rows. Each says why: a patch past the diff cap (read it with `t.diff(path=...)` and split the change), or a hunk that would not come back out alone because another hunk depends on it.
- An `unnoticed` hunk is inside a test module in a source file. It is the test itself; the path rule could not tell.
- A red check counts as noticed whatever made it red, a compile error included. `refute` says a test would notice, not that the test is right.
