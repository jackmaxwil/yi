---
version: 0.1216.0
decisions: D664
issue: Refs #2515
decision: a grey tool card's result is one readable tone on the plain ground with three marks left standing, a verdict word at the start of an output row, a path's hue and a read's dim line numbers; no band, no code colour and none the program printed (revises the grey side being one dim tone on a band with no path hue) | the owner, shown result text measuring 2.5:1 on its band and a failed check in the same grey as a passing one: "Can you propose an improved design instead of the grey text for the results?", and of this design "Build both" | reversible by giving `Theme::tool_text` the dim style back, `card` its band and `Painter::card` a painter that flattens every span
ledger+: TUI | a grey card's result is one readable tone on the plain ground that keeps a verdict word at an output row's start, a path's hue and a read's dim line numbers (`result_paint::a_grey_result_is_readable_and_marks_what_a_reader_acts_on`, T0)
cut: none crates/tui/src/pycell.rs
cut: none crates/tui/src/result_paint.rs
cut: none crates/tui/tests/result_paint.rs
cut: none skills/yi/theme/SKILL.md
raise: crate tui +253, crate types +165, tests +347, comments +12
---
A grey tool card's result is readable. The result text was a dim grey on a lighter band, 2.5:1, and a failed check looked the same as a passing one. It is now one quiet tone on the plain ground, 7.2:1 on the built-in dark palette, with the band gone. Three marks stay in it: a word such as `FAIL`, `error`, `warning` or `ok` at the very start of an output row takes its colour, a file path keeps its tint, and a read's or a search's line numbers are dimmer than the code. Code is still not coloured on the grey side, and the colour a program printed is still dropped. `theme.toolColor` on is unchanged.
