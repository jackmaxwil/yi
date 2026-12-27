---
name: recipes
description: Whole pieces of work in one kernel call, proven in a fork
covers: tool:ipython
match_phrases: |
  ask: use a recipe | run a recipe | run recipe | kernel recipe | yi recipe
  ask: list the recipes | which recipes exist | fix until tests pass in fork
  ask: proven in a fork | whole task in one call | same change many files
  ask: sweep the repo and fix | fan out over files | migrate every file
  ask: recipe summary | take the recipe patch
near_miss: |
  Find me a recipe for lentil soup.
  Add a recipe to the justfile.
  Import the just recipes as tools.
  What are the steps of this task?
---

# Recipes

A recipe is a loop the kernel runs for you: it plans, writes in a fork, checks with code and hands back rows. You make one `ipython` call and `print(r.summary)`: the counts, each proven and left row, the patch held in the fork and the call that takes it. "Proven by tests" is what it says: once the work is merged, the drive row still asks you to run the program and show it. A recipe that could not start says so in `r.asked` and changes nothing. Nothing here touches your files or merges anything: you read what came back and merge, or not. A recipe's fork, diff and merge are git's. Called in a folder that is no git repository, it first has the host run `git init` there and commit the folder as it stands, and the summary's second row says it did. A folder over 500 MB, one this user cannot write to, or a machine with no git, gets `r.asked` instead and nothing is started.

A writer works in a copy, which is another directory. Write the task with paths from the folder's root (`src/a.py`); where it names this folder in full (`/app/src/a.py`), the recipe rewrites that to a path from the root in every brief and proof, so the copy is what gets written and judged. The planner is told the root, and each writer gets 24 turns, twice a worker's own.

```text
await yi.recipes.do(task, area=[], tree=None)      -> picks one of the calls below from what it is given
await yi.recipes.bisect(check, good)            -> commit, subject, changed, why, checks
await yi.recipes.refute(tree, check, paths=None) -> unnoticed, untried, tried, summary
await yi.recipes.fix(task, area=[addresses])     -> tree, claims, left, summary
await yi.recipes.unblock(tree)                   -> the gate's rows still red, [] when green
await yi.recipes.answer_review(findings, tree)   -> tree, replies, claims, left, summary
await yi.recipes.investigate(question, area=[])  -> answer, quotes, read, summary
await yi.recipes.sweep(task, old_form)           -> tree, claims, left, summary
await yi.recipes.remove(task, names)             -> tree, claims, left, summary
await yi.recipes.feature(task, area=[])          -> tree, claims, left, findings, summary
```

Start with `do`. `await yi.recipes.do("rotate() drops the last line at size 0")` classes the task with one tool-less call and runs the recipe that fits; a question is investigated, a list is findings answered on `tree`, a `Tree` has its gate repaired. Call a recipe by name when you already know which one, or to pass what only it takes.

`do` is also the one call that outlives its cell. When the work is not done as the cell's time runs out, `r.running` names it and the cell returns; the work goes on, and when it ends you are woken with its summary. `await yi.recipes.result(name)` then returns the same outcome `do` would have. End your turn after a hand-back: there is nothing to poll.

`check` is a shell command whose exit is the verdict, as in `t.check(cmd)`. Keep it narrow: one test, one package. It runs once per step.

| You have | Call | Read |
|---|---|---|
| A test that passed at a commit you can name and fails now | `b = await yi.recipes.bisect("cargo test -p x name", good="1a2b3c4")` | `b.commit`, `b.subject`, `b.changed` |
| A change with tests, and a doubt the tests would notice it breaking | `r = await yi.recipes.refute(fork, "cargo test -p x")` | `r.unnoticed`, each a `{path, line, hunk}` |
| One defect you can point at | `r = await yi.recipes.fix("rotate() drops the last line at size 0", area=["local://src/rotate.rs"])` | `r.claims`, `r.left`, then `(await r.tree.diff()).files` |
| A gate that refused a tree | `left = await yi.recipes.unblock(fork)` | `left`, each a `{path, line, text}` |
| A question about the code: why, where, whether | `r = await yi.recipes.investigate("Where is the retry budget set?")` | `r.answer`, `r.quotes`, each `{url, line, text}` found on its line |
| The same edit at many sites | `r = await yi.recipes.sweep("Rename retry_budget to retry_limit", old_form="retry_budget")` | `r.claims`: no tracked line holds the old form |
| Something to delete | `r = await yi.recipes.remove("Remove the legacy exporter", names=["LegacyExporter"])` | `r.claims`: no tracked line names it |
| A change across files | `r = await yi.recipes.feature("Add a --since flag to yi log", area=hits)` | `r.claims`, `r.left`, `r.findings` |
| A reviewer's findings on a tree | `r = await yi.recipes.answer_review(findings, fork)` | `r.replies`, each `{finding, real, fixed, reply}` |

## How calls combine

`bisect` then read: the commit it names is where to look, and `b.changed` is the list of files to open first. `refute` wants a tree that holds the change: `f = await rlm.tree().fork("change")` copies your uncommitted edits, and a child's tree is `h.tree`. Run it before you call a change tested. A hunk in `unnoticed` is code that can be taken back out with every test still green, so either a test is missing or the hunk is.

`refute` takes one hunk out at a time and skips test files, Markdown and hunks that add a test. `paths=["src/x/"]` keeps it to what you changed on purpose.

The three that write are built from the same steps: one tool-less planner answers with edits, each naming what its writer reads and the one command that proves it; each writer is a worker in its own copy of the tree; a copy is merged only when its proof says so; then the project's gate runs and is repaired from its rows. So give them what a planner needs and nothing about how to run: no token count, no time limit, no retry count.
Each distinct proof proposed by the planner needs a person's approval before it runs, even in yolo mode. The prompt shows the exact command. With no person to approve it, that edit gets no writer and its reason is returned.

- `fix` plans two edits. The test lands only if its own command is red without the change, and the change only if that command turns green. `r.tree` is the fork: `await rlm.tree().merge(r.tree)` takes it, `await r.tree.discard()` drops it.
- `unblock` needs the project's gate, `check.gate` in the config. It repairs until the gate is green or a round leaves as many rows as it found.
- `answer_review` judges every finding real or settled before it edits anything. A finding is a string or `{path, line, text}`; the reply to a settled one is the reason, ready to post.
- `investigate` changes nothing. Readers get one shard each and no tools, a quote survives only when the host finds it on its line, and the answer is drawn from the surviving quotes alone. Reach for it before `fix` when you cannot yet point at the defect, and pass what it read on: `area=r.read`.
- `area` is where reading starts: addresses, rows from a grep or a red check, or a `yi.slice.Slice`. Leave it out and the recipe takes what `get_context` ranks for the task, or else the ten files a word search finds most of the task's own words in. Name the function or the file in the task and that search finds it. When neither finds anything, `do` and `feature` treat the task as a build from nothing: the plan is shown the folder's file names (200 at most) and the summary's second row says so.
- `sweep` does one file first and only then the rest, each writer shown the first file's patch; the gate runs once at the end, since a rename is red until every site has moved. `old_form` is a name, matched as a whole word.
- `remove` finds every place that names what goes, plans users first and the deletion last, and searches again at the end.
- `feature` narrows an area too big for one brief with readers, plans once, writes a copy an edit, gates, and returns a reviewer's `findings`, each on a quoted line. It acts on none of them: pass the ones you agree with to `answer_review` with `r.tree`.
- A claim that reads `green; not seen red without the change` means the change added no test file, so nothing showed its proof failing before. `r.tree.both(cmd, [test paths])` is how you check one yourself.
- Run `refute` on `r.tree` before you merge a fix: red then green says the test notices the change, `refute` says whether it notices all of it.

## When it goes wrong

- `r.asked` says the host has no room to start this now. Load, memory, disk or the lanes were full; nothing ran. Call again when what is running has finished.
- `r.running` is set. Nothing is wrong: the work outlived the cell. Do not call `do` again for the same task; wait to be woken, then read `yi.recipes.result(name)`.
- `yi.recipes.result(name)` raises. The run failed after its cell returned, and this is its error; the wake said so. A kernel restart loses a run: call `do` again, and every tool-less step it already finished is answered from memory.

- `r.asked` from `fix` or `investigate` says nothing was found to read. No `area` was given and no file matched the task: pass the addresses to start from, such as what a grep found.
- `r.asked` says the first site did not land. `sweep` stopped before touching the others: read `r.left[0]["why"]`, then call again with a task that says how the change should differ.
- `r.left` after a sweep or a removal holds rows with a `path` and a `line`. Those lines still hold the old form or the name. Edit them yourself in `r.tree`, or call again on what is left.
- `r.asked` says the plan holds no edit, or that no reader could quote a line. Nothing was written. The area is the wrong place: pass a better one.
- `r.answer` is `None` and `r.summary` says no line that was read answers it. The area was the wrong place, or the readers quoted nothing that is on its line. Widen `area` and ask again; `r.read` says what was covered.
- `r.asked` says the planned proof cannot run here, or a `why` says a proof could not run or that no writer was started. The shell did not find the command the planner chose (`python` where only `python3` exists, a binary nobody built, a sentence where a command belongs), or Python did not find its module (`pytest` not installed), and a second plan told so chose no better. An edit with such a proof gets no writer, since nothing could judge it. Say in the task which command runs one test.
- A proof is not approved. The command was refused or no person was available. No writer ran for that edit. Review the command and call again with a person attached.
- `r.left` has a row whose `why` says a proof is green, not red. The planned test passes without the change, so it proves nothing: the defect is not where the task says, or the test does not reach it. Read the row, sharpen the task, call again.
- `r.left` has a row whose `why` says a proof is red, not green, or that it conflicted. That edit was taken back out and tried once more on top of the others; what you have is the tree without it. The reason comes first and the proof's command last; a row the summary cut says so, and `r.left` holds it whole.
- The summary says the project's own gate did not run. No `check.gate` is set, so nothing is counted as left for it and each change stands on its own proof alone. Set `check.gate` to have the whole judged.
- `unblock` returns one row with no `path` that says the gate could not be judged. Nothing was repaired: fix what the row names.
- A reply reads `not fixed: the plan gave it no edit`. The planner skipped a real finding. Call `answer_review` again with that finding alone.
- A printed row says a loop stopped at the rounds cap. The rows left are in the result; the same call again goes on from the tree as it now is.

- `b.commit` is `None` and `b.why` says the check passes at the head commit. No commit broke it: the break is in files nobody committed. Run `refute`, or read `rlm.tree().diff()`.
- `b.why` says `good` is not a good commit. The check fails there too. Pick an older commit, or the check never passed.
- `b.why` or an `untried` row says the check could not be judged. That is `abstain`, not red: the reason names a budget, a queue or a sandbox. Fix that and call again.
- `bisect` raises on `merge-base --is-ancestor`. `good` is not in this branch's history.
- `r.summary` says the check is red on the change as it stands. Undoing hunks proves nothing until the change passes its own check.
- `r.untried` has rows. Each says why: a patch past the diff cap (read it with `t.diff(path=...)` and split the change), or a hunk that would not come back out alone because another hunk depends on it.
- An `unnoticed` hunk is inside a test module in a source file. It is the test itself; the path rule could not tell.
- A red check counts as noticed whatever made it red, a compile error included. `refute` says a test would notice, not that the test is right.
