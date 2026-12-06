---
version: 0.1304.0
issue: Refs #2663
growth: +396 the checkpoint type, the editor's own model file and seven tests; weighed deleting the rows cache (worth 2,595 µs a frame) and folding the two seek tests into one, and kept both
raise: crate console +396
raise: tests +289
raise: comments +11
cut: crates/console/src/model.rs | pub primed: Option<(usize, yi_tui::highlight::Lang)>, | replaced by the parse checkpoints in primes.rs; Editor itself moved to editor_model.rs, re-exported from model
cut: crates/console/src/app/editor.rs | && let Err(error) = editor.check_disk() | a poll now collects what each file reports and repaints only when one moved
cut: crates/console/tests/editor_view.rs | fn the_primed_state_is_cached_and_advances_with_the_viewport() -> TestResult { | the field it asserted is gone; a row reached by a seek now has to colour as a parse from row 0 does
---

The console's editor panel kept one syntax parse state, so any seek that was not forward — a scroll up, a reload, an edit above the view — replayed every row above the viewport to rebuild it. It now keeps checkpoints at every 128th row plus the state at the row last drawn, so a seek back replays at most one stride and a redraw at an unchanged row parses nothing. Drawn rows are kept with the input they were drawn from (text revision, scroll, width, height, selection, the stale banner, the palette), so a frame with nothing moved no longer re-highlights its window. The one-second disk poll now repaints only when a file was reloaded or first seen to change, instead of every second regardless.

Measured on the release build with a 20,000-row file scrolled to its end: a warm frame fell from 2,600 µs to 5 µs, a scroll back up from 1,973 ms to at most 12 ms, and an idle panel no longer redraws once a second. A one-row scroll still parses one row.

The state resumed from a checkpoint colours a row identically to a parse from the first row; that is asserted, because a comment or string opened higher up is exactly what a wrong checkpoint would paint as code. Opening a file directly at a deep row, or a reload of a file that changed while the pane sits deep, still parses every row above that row once: the state at row 5,000 needs the 5,000 rows before it, and there is no checkpoint to resume from in either case.
