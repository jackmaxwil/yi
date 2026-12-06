---
version: 0.1308.0
decisions: D785
issue: #2667
decision: a frame's colour is test data, a grammar table walks the pack itself, a paint has a measured budget, and a result row's shape is one enum rather than nine branches | the audit showed no gate could see colour, eleven grammar names had no case, and a paint cost could not be argued with a number | reversible by deleting the sidecar writer, the counters, the shape enum and the budget test, one commit
raise: crate tui +242, crate console +31, tests +430, comments +4
shares: #2666 the theme contrasts in docs/YI_DESIGN.md, only where they state a tool card default
shares: #2660 the theme keys in crates/types and the paragraphs that state their default
shares: #2657 the theme keys in crates/types and their reference rows
shares: #2656 the theme rows in settings.json and their reference rows
growth: +588 new measurement and test surface (counters, frame sidecars, the 59-grammar table, the shape enum, the paint budget); deletion was weighed first and taken: the 38-row scope table, `refined`, the fifteen-language inference and the console's `highlight_line` wrapper are gone, 55 lines out of the highlighter and 11 out of the console
ledger+: TUI | a frame dump carries a style sidecar, so a lost colour can fail a test for the first time (`capture::tests::a_snap_carries_the_colour_of_every_cell`, T0; `tui_drive::a_coloured_result_row_reaches_the_drive_frame`, T2)
ledger+: TUI | every grammar the pack ships has a case and every row a card is given reaches the screen (`highlight::every_grammar_the_pack_ships_colours_something`, `result_paint::every_row_a_card_is_given_reaches_the_screen`, T0)
ledger+: TUI | a frame's paint has a measured budget on the dist profile, `just frame-budget`, 258.6 ms for 2070 rows at the baseline (`result_paint::a_frame_paints_within_the_budget`, T2)
ledger+: TUI | a result row's shape is one enum the painter reads, not nine branches (`result_paint::shape_tests::every_row_shape_resolves_from_the_table`, T0)
cut: crates/console/src/panes.rs | fn highlight_line( | the wrapper only forwarded to `highlight::spans`, which the call site now does itself
cut: none crates/tui/src/result_paint.rs
cut: none crates/tui/src/capture.rs
cut: none crates/tui/src/drive.rs
---

Five stages of the colour plan, landed in one tree after the counters.

A frame's colour is test data now. Every kept frame and every snap writes a `.styles.jsonl` beside
its text dump: a row, and for each run of same-styled cells its column, length, foreground,
background and modifiers. A colour regression used to be invisible to the suite because a frame
dump is text; a journey test now drives the real binary and asserts a coloured cell reaches the
frame.

A grammar table walks the pack itself. The pack ships 59 grammars, not the 44 the build list names,
and a case is written for every one of them, keyed by the grammar's own name. Each case must yield
at least one token, and only Plain Text and the embedded git helper are allowed none. A new grammar
arriving in the pack fails the test until someone writes its case, which is how eleven languages
shipped with no colour test at all.

A paint has a measured budget. The fixture is 173 cards and 2070 rows of this repository's own
source, and the dist profile paints it in 258.6 ms at the slowest of five. `just frame-budget` runs
it and fails past 400 ms, 1.55x that reading, with the number written beside the assertion.

A result row's shape is one enum. The nine branches in `result_paint::body()` are a `Shape` enum
and a match: header, pathed, hit, numbered, break, hidden, note, plain. A new shape is a variant,
and a unit test asserts each one still resolves.

One deletion of substance: the console's `highlight_line` wrapper, which only forwarded to
`highlight::spans`. The console already painted through the shared painter, so "one painter" was a
wrapper, not a rewrite, and the cross-caller test proves the notebook and the card agree.
