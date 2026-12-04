# Recipes and supervisors

Two ways to hand Yi more than one step. A recipe is one kernel call that does a whole job in a copy
of the tree. A supervisor is a child agent that splits a large job by area and delegates it.

## Recipes

The model calls them from a cell, and you can ask for one by name ("use the bisect recipe"):

```python
r = await yi.recipes.do("rotate() drops the last line when size is 0")
print(r.summary)
```

`do` reads the task, picks the recipe that fits and runs it. Each recipe plans, writes in a fork,
checks with code, and hands back what it proved and the patch it holds. Nothing touches your files
until the patch is merged.

| recipe | does |
|---|---|
| `fix` | fixes one defect and proves it |
| `feature` | builds a feature with its checks |
| `investigate` | answers a question with quotes from the code |
| `sweep` | replaces an old form everywhere it appears |
| `remove` | deletes named code and what only it used |
| `answer_review` | answers a list of review findings |
| `unblock` | repairs the checks that are red |
| `bisect` | finds the commit that broke a check |

- **Long ones.** A recipe that outlasts its cell keeps running and wakes the session when it ends.
- **Plain folders.** In a folder that is no git repository, a recipe first starts one and commits
  the folder as it stands, and says so.
- **Proofs.** A proof command the shell cannot run is no verdict, and a planned proof asks you
  before it runs.

## Supervisors

```python
h = await rlm.run("Port the storage layer to the new API", role="supervisor",
                  partition=["local://crates/store"])
print(await h.result())
```

A supervisor reads one area, writes the split as plan rows, and lets Yi run each row with its own
child. It cannot edit anything itself. It answers once, with its outcome, the evidence, its warnings
and what it left undone.

- **When.** One file or one chain of steps: do it yourself. A few areas you can brief: readers and
  workers. More areas than you can read well: one supervisor per area.
- **The hint.** When a session has more than four different briefs in flight, Yi says a supervisor
  exists. It never refuses the spawn.
- **Red checks.** Under a supervisor a row whose check fails is a warning beside its result, not a
  failure, since not every kind of work can be proven by a command.

How plans, contracts and subagents work underneath: [How Yi works](how-yi-works.md).
