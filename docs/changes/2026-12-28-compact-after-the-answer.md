---
version: 0.1655.0
decisions: D981, D982
issue: Closes #3309, Closes #3310, Refs #1764
growth: +635 the carried files and pins are 390 of it, a read back through the session's own `read` with ranges, tags and a named cut, and the rest is the second limit and the check that nothing is still going; deleted `should_compact`, `reserve_compaction` and `CompactionRun`, and `/compact` now shares the path an answer takes
raise: comments +43
raise: tests +645
raise: crate context +12
raise: crate runtime +605
raise: crate tools +7
raise: crate tui +11, crate types +5
decision: a finished answer past 45% of the window is followed by a compaction, and unfinished work compacts past 80% of it or at the reserve, whichever is sooner (amends D338, D847) | a replay of 75 long root sessions had the model read the same file again after 18.0% of cuts made in the middle of work and 8.7% of cuts made after an answer, so the cut moves to where the work has ended | drop `Moment::Answered` and `WORKING_PERCENT` in crates/context/src/policy.rs
decision: a compaction carries the pinned results and the files edited since the last one word for word, at most 10,000 tokens, read again from disk through the session's own `read` (amends D115, D388) | a summary loses exact file text, and an edit needs the lines and their tag; in the same replay forced reads fell from 8.7% to 1.9% after an answer | remove crates/runtime/src/compaction/kept.rs and its call
ledger~: context P1–P19; prefix-aligned P7 | compaction due while the whole request leaves the reserve for the summary (D338; | compaction right after an answer past 45% of the window when nothing is still going, during work past 80% of it or at the reserve for the summary when that is sooner, with pinned results and edited files carried over word for word (D338;
shares: #3292 it adds the second-opinion command and edits other lines of the session, wiring, terminal and design files; the two merge without a conflict
shares: #3298 it adds language help and edits other lines of the session, wiring and design files; this change adds no conflict to its merge
shares: #3284 it edits other lines of the doctrine and the design; the two merge without a conflict
shares: #3312 it edits other rows of the design; the two merge without a conflict
shares: #3141 it also reworks how a compaction is priced, and has conflicted with main since before this change; this change adds no conflicting file, and whoever merges main into it checks the two limits against its new token count
cut: none crates/runtime/src/compaction.rs
cut: none crates/runtime/src/session.rs
cut: none crates/runtime/src/session/run.rs
cut: none crates/runtime/src/reclaim.rs
cut: none crates/runtime/src/prompts/doctrine.md
cut: none crates/context/src/policy.rs
cut: none crates/context/tests/primitives.rs
cut: none docs/YI_DESIGN.md
---
Yi now compacts at the moment its context matters least: right after it answers. A root session
that stays open compacts once the answer leaves the window past 45%, unless a command, child, test
run, debugger, `wait` or watch is still going, a message is waiting, or the turn failed or was
interrupted. A message sent while it compacts waits and then starts; the terminal lists it under
`Queued`, where the up key takes it back, instead of showing nothing until it runs. Work still going is left alone
until 80% of the window, or until the reserve for the summary request when that comes first.

A compaction also carries exact text now. Pinned results and the files edited since the last
compaction ride beside the summary, up to 10,000 tokens, read again from disk with current tags, so
the next edit needs no read. What does not fit is cut with a row that names the read.

Both limits come down to `compaction.at` when that is lower. The compaction after an answer respects
the pause after three failures, and never counts as a refill, so ordinary long answers cannot switch
auto-compaction off. The `warn` and `compact` levels a status frame carries follow the new limit.
