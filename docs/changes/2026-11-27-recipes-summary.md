---
issue: Refs #2413
decision: a recipe called in a plain folder starts a git repository there | a recipe's fork, diff and merge are git's, so outside a repository every recipe stopped before any change: 6 of 7 calls on a Terminal Bench v4 slice | delete the folder's `.git`
raise: crate runtime +21
raise: tests +27
raise: comments +2
---
A recipe's result is now one printout, and its planning calls stop reasoning about text they were handed. Measured over 28 paid recipe runs on two models, 64% of a run's wall time was inside the recipe and 32% was the main model afterwards; inside, a helper was running 98% of the time and the tool-less planning calls (`judge`, `draft`, `locate`) were 76% of helper seconds. On `tencent/hy4-flash` 23 planning calls ended at the length stop with no answer after about 120 s each, at low, minimal and medium alike; the same call with reasoning off answered in 4 s. Afterwards the main model spent about 80 s finding the patch, because the result carried none, and merged in 10 of 28 runs.

`r.summary` is the whole result to print once: the counts, each proven and left row, the patch the fork holds and the calls that take or drop it. The patch is cut at 12,000 characters with a row at the cut that names what was kept, the cap and the call that reads one file whole. Planning calls ask with `thinking="off"`; a model that cannot switch reasoning off runs them at its lowest level. `fix` reads its test's red by the change's own command, since a planner told that a proof exits 0 wrote the test's as `cmd; [ $? -ne 0 ]`, which reads green while the test fails. Every writer's brief ends with the command its edit is judged by. The three review lenses read together. `do` returns one `asked` row when a recipe stops before any change, where it raised before.

The bundled OpenRouter table gains `tencent/hy4-flash`, whose provider row says reasoning is not mandatory and names no effort levels, so that `off` reaches it.

On four calibrated tasks, two runs each, a recipe run on hy4-flash went from 326 s to 240 s and passed 16 of 16; on Haiku it did not move (about 156 s). By hand the same tasks take 79 s and 119 s, so a recipe is still the slower path at this size.

The once-a-session line on a root's third read no longer counts a read of Yi's own addresses (`yi://tools/...`, `yi://skills/...`): opening a guide is not reading files one at a time, and the line had landed on the third built-in guide a session opened, which moved that guide's pinned body.

A recipe called in a folder that is no git repository now starts one: `git init`, then one commit of the folder as found. The host's own git makes it, through a new `tree.start` request, because the sandbox lets no shell create a `.git`: a first build that ran `git init` through the session's shell was refused with `Operation not permitted` on its first real run. The summary's second row says a repository was started. Before this every recipe stopped with "is not inside a git repository", which on a 12-task Terminal Bench v4 slice was 6 of the 7 recipe calls the model made. The folder is asked about once per kernel and before any model call, so a refusal costs nothing. A folder over 500 MB is refused with a row naming the size, the cap and the way round it, because every fork copies the folder again; a machine with no git is refused the same way.

`rlm.places` no longer reads a frame Python names in angle brackets (`File "<frozen runpy>", line 203`) as a file. The same real run stopped on it next: the frame became a row, the row became an address a writer was handed, and the spawn refused `tree://t20e6a193/<frozen runpy>` as a url with whitespace in it.
