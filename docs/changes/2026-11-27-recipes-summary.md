---
issue: Refs #2413
raise: crate runtime +3
---
A recipe's result is now one printout, and its planning calls stop reasoning about text they were handed. Measured over 28 paid recipe runs on two models, 64% of a run's wall time was inside the recipe and 32% was the main model afterwards; inside, a helper was running 98% of the time and the tool-less planning calls (`judge`, `draft`, `locate`) were 76% of helper seconds. On `tencent/hy4-flash` 23 planning calls ended at the length stop with no answer after about 120 s each, at low, minimal and medium alike; the same call with reasoning off answered in 4 s. Afterwards the main model spent about 80 s finding the patch, because the result carried none, and merged in 10 of 28 runs.

`r.summary` is the whole result to print once: the counts, each proven and left row, the patch the fork holds and the calls that take or drop it. The patch is cut at 12,000 characters with a row at the cut that names what was kept, the cap and the call that reads one file whole. Planning calls ask with `thinking="off"`; a model that cannot switch reasoning off runs them at its lowest level. `fix` reads its test's red by the change's own command, since a planner told that a proof exits 0 wrote the test's as `cmd; [ $? -ne 0 ]`, which reads green while the test fails. Every writer's brief ends with the command its edit is judged by. The three review lenses read together. `do` returns one `asked` row when a recipe stops before any change, where it raised before.

The bundled OpenRouter table gains `tencent/hy4-flash`, whose provider row says reasoning is not mandatory and names no effort levels, so that `off` reaches it.

On four calibrated tasks, two runs each, a recipe run on hy4-flash went from 326 s to 240 s and passed 16 of 16; on Haiku it did not move (about 156 s). By hand the same tasks take 79 s and 119 s, so a recipe is still the slower path at this size.

The once-a-session line on a root's third read no longer counts a read of Yi's own addresses (`yi://tools/...`, `yi://skills/...`): opening a guide is not reading files one at a time, and the line had landed on the third built-in guide a session opened, which moved that guide's pinned body.
