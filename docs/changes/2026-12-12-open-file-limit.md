---
issue: Refs #2927
raise: crate cli +18, tests +37, comments +2
---
A long-lived daemon worker stops failing `bash` with `Too many open files`. macOS gives a process a soft limit of 256 open files, and each loaded Python kernel holds several, so a few dozen kernels used it up. `yi` now raises its soft limit at start, to the hard limit or 10,240, whichever is lower; its children inherit it.

A Python cell that raised is now checkpointed like one that passed. It already counted as unsaved, so the worker kept its session and kernel loaded until a later cell passed.

Sessions whose snapshot has to leave a variable out still stay loaded; bounding them would drop live variables and needs a decision (#2927).
