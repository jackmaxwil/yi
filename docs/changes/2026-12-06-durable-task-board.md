---
version: 0.1405.0
issue: Refs #2682
shares: #2705 the task board builds on the session-tools branch; this PR does not rework its lines
shares: #2726 the task board adds additive board types and one runtime seam beside the rewind changes
shares: #2724 the task board adds task wire types beside that PR's roundtrip changes
growth: +1057 the task board's shapes, its store, ops, view and the tools seam, plus the shell registration; weighed deleting the notifier move (it is a move, not a copy, and lands with the panel) and building each surface's rows instead of one shared view
raise: tests +1073, comments +52, crate tools +67, crate types +316, crate runtime +724, crate console +5, crate tui +59
---

A session's transcript now carries a task board: every background shell it leaves running is a
`custom{task}` row, and the whole board rides each entry the way `custom{todo}` does, so the newest
entry is the state and a resume replays nothing. A row open under another run reads `lost` and names
that run, because job numbers restart in a new process and a child's roster is empty after one;
nothing else tells a dead job from a live one. Past `MAX_TASKS` the board evicts settled rows oldest
first and never an open one, and the count of what went rides the board so a view can say so.

`crates/types/src/task.rs` holds the shapes (`TaskId`, `RunId`, `TaskKind`, `TaskState`,
`TaskOutcome`, `TaskRef`, `TaskRecord`, `TaskBoard`, `TaskBoardRecord`, and the `BoardRow`/`BoardView`
both surfaces will draw), additive with `Other(String)` arms and a committed fixture.
`crates/runtime/src/task/` holds the store interned by session file, its ops, the view and the
`TaskRegistrar`; `crates/tools/src/task.rs` is the seam a tool registers through, so yi-tools never
depends on yi-runtime. A backgrounded bash call and a job a kernel cell spawns register their row at
the call that starts them, the completion wake settles it with the exit code it already carries, and
a session's end settles the shells it was holding as killed.

Shell rows land first. Child and ask rows, the `task` tool, the panel in both surfaces and the
notifier follow on this branch.
