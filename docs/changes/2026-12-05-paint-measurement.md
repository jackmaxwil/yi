---
version: 0.1309.0
decisions: D786
issue: #2667
decision: a paint counts itself in eight always-on counters and a headless run writes them beside its frames as `paint.json`, which `just colour-report` prints; nothing about a colour claim is argued from a screenshot again | the audit found no number anywhere for how much of a view carries a grammar, and the first run of the report showed the figure was zero of 4,413 rows in the tool-highlight scene | reversible by deleting the counters and the recipe, which nothing else reads
raise: crate tui +253, tests +110, comments +6
ledger+: TUI | a headless run writes what its paint did beside its frames, and `just colour-report <frames>` prints rows by grammar against rows by prose, parses, cache hits and misses, lines past the cap, folded rows and cards cut by the budget (`cell::tests::a_colour_report_counts_rows_by_grammar_and_prose`, T0)
cut: none crates/tui/src/cell.rs
cut: none crates/tui/src/result_paint.rs
cut: none crates/tui/src/highlight.rs
cut: none crates/tui/src/wrap.rs
cut: none crates/tui/src/drive.rs
---

A paint now counts itself. Eight counters, always on and relaxed: rows drawn with a block's grammar,
rows drawn as prose, lines parsed, cards served from the cache, cards painted, lines past the 16 KB
cap, rows a card folded, and cards cut by the row budget. The headless drive writes them as
`paint.json` beside the frames it already dumps, and `just colour-report <frames-dir>` prints them.

The first reading is the reason it exists. On the tool-highlight scene, which is a read of a file, a
`cargo` output and a search with context, the report says 4,413 rows painted as prose, zero painted by
a grammar, four lines parsed. Results are one grey tone out of the box now, so that is the expected
shape, but it is the first time the figure existed at all: colour coverage of a real view had no
number anywhere in the repo, and every claim about it was an impression.

Two of the eight are the quiet losses the audit listed. A folded row and a line past the cap both lose
colour without a notice, and both now count, so the next change that makes them worse says so in a
number rather than in a screenshot.
