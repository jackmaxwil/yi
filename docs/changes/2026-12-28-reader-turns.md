---
version: 0.1642.0
decisions: D964
issue: Closes #3300
decision: every child role has one request cap, 60 by default and 200 at most, a reader compacts like a worker, a child with a deadline starts turns until its last word is due, and `rlm.ask` keeps a child that is still working when its wait runs out (revises the caps of 3 and 10 for a reader, 12 and 40 for a worker, 20 and 40 for a supervisor) | 45 of 56 recorded readers were cut off at 3 turns; of 141 uncapped read-only runs over this repository 1% had opened every file their answer names in 3 turns, 60% in 40, 83% in 60 and 91% in 80 | `DEFAULT_TURNS` and `MAX_TURNS` in `subagent/reader.rs`
raise: comments +2, tests +109
cut: python/yi_runtime/src/yi/recipes/atoms.py | WRITER_TURNS = 24 | a writer's own cap was a raise over the worker's 12; under the shared 60 it would be a cut
cut: none crates/runtime/src/subagent/reader.rs
cut: none python/yi_runtime/src/rlm/__init__.py
shares: #3292 reader.rs, YI_DESIGN.md and the ideate skill: this branch changes the turn caps and turns compaction on, #3292 adds a host voice and seed beside them; the two merge clean
shares: #3298 docs/YI_DESIGN.md: this branch edits the reader paragraph only, and the two merge clean
shares: #3284 docs/YI_DESIGN.md: this branch edits the reader paragraph only, and the two merge clean
shares: #3141 docs/YI_DESIGN.md: this branch edits the reader paragraph only; #3141 conflicts with main there already, on other lines
---
**Subagents get time to find the answer.** A subagent asked a question had three turns, and the
third had to be the answer, so four in five were cut off while still looking. Every subagent now
gets 60 turns unless the call names another number, up to 200. It is a ceiling: one that has its
answer still stops there. A long search trims its own context when the model's window fills.

A subagent given a time limit works until its final answer is due. One given 30 minutes used to be
stopped after 26 and now goes on to just past 28.

When `rlm.ask` stops waiting after nine minutes, the subagent is no longer deleted with its work.
The error names the call that reads its answer.
