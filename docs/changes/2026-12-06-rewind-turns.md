---
version: 0.1400.0
decisions: D850, D851, D852
issue: Refs #2682
shares: #2705 rewind turns build on the session-tools branch; this PR does not rework its lines
shares: #2724 rewind turns add a checkpoint wire case beside this PR's changes
cut: none crates/runtime/src/checkpoint.rs
cut: none crates/runtime/tests/undo_to.rs
growth: +241 the turn walk, the preview and the scope split are +241 src lines against the fork (runtime checkpoint +223, lib +2, tools plan/restore +10, types anchor +4, the acp and cli arms +2 each); weighed deleting the per-call `tree_snapshot` records and the `undo_target` walk, kept both because D537 and the redo rule rest on them
raise: crate runtime +221, crate acp +2, crate tools +10, crate types +4, tests +426, comments +20
decision: a turn is one `TurnStart` paired with the nearest `TurnEnd` before the next start, and an `Undo` record is not a turn | a picker row must name one turn's files, and a flat newest-first capture list cannot pair anything | the pairing rule is one function, `turns`, and dropping it returns the flat list
decision: the anchor is an optional `leaf` on `CheckpointData`, not a second record | one record, one pairing rule, and an older build ignores the field rather than failing on it | the field is additive and defaulted; deleting it leaves every stored line readable
decision: scope is one enum of three values, carried as a string on the wire | an unknown scope must re-emit verbatim rather than fail a stored record, and a host that predates it must keep working | parse with a fallback to `Both`, the shape `CheckpointAt::Other(String)` already uses
---

A rewind now asks one question and answers it exactly. The session store already recorded a tree at
each turn's start and end; nothing paired the two, so no surface could say "turn 4, 12 minutes ago,
fix the parser" or show what restoring it would move. `turns` walks the `main` lane's checkpoints
and pairs each start with the end recorded before the next start, 1-based from the oldest, resolving
the user message the turn opened on. An `Undo` record is skipped: it is what makes the second undo a
redo, not a turn.

`Checkpoints::restore` splits into `plan` and `restore`, where `restore` is `plan` then apply, so a
picker's preview is literally the list the act will apply. `preview` returns that list with nothing
written, and refuses an open turn rather than compute a change set from an unpaired start.

`Scope` names what moves: `Conversation`, `Files` or `Both`. `restore_scoped` is the one path every
surface calls; `restore_files` is the files-only exception, which records its `Undo` with `after` so
the next undo reverses exactly what it moved. A hard files failure aborts the pair and moves nothing,
because a conversation rewind over files that never moved leaves the later turns' files
indistinguishable from the user's own edits.

The anchor is the `main` lane's leaf read at capture time, inside the one lock the append already
takes, so a turn pairs with the conversation it opened on even after a rewind moved the lane. A read
failure writes no anchor and never fails a turn.

Deliberate ceiling: a path the user changed after the turn ended is kept whole, never merged (D248),
and the preview names it before the act does.
