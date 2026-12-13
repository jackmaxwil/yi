---
issue: Closes #2944
raise: tests +4
---
Five ACP protocol tests that hold a turn open with a bash `sleep` or wait loop now spawn the worker with `--yolo`, as the neighbouring blocking-tool tests already do. Since auto became Run-or-Refuse (0.1437.0), an uncertain command with no classifier configured is refused in about 2 ms, so the turn each test meant to hold ended at once and its mid-turn assertion raced the turn's end: the gate (test) job failed on one or two of them on most PR runs. No product behavior changes.
