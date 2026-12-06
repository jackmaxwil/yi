---
version: 0.1306.0
decisions: D783
issue: #2667
decision: a tool card's result is one grey tone unless `theme.resultColor` is set to true, while the call stays coloured unless `theme.callColor` is false and `theme.toolColor`, the older switch for the result, colours both only when it is on (revises D774, where both sides were on unless set to false) | the owner, planning this session: "1. make tool call results grey by default", after the result side's language colour proved inconsistent from row to row | reversible by shipping `false` for the result side again in `Theme::carded` and the two settings rows, which is this change's own default put back
ledger~: TUI | the code a tool call ran is coloured unless `theme.callColor` is off and its result unless `theme.resultColor` is off, each side one tone with no colour when off (`result_paint::the_call_and_the_result_are_coloured_apart`, T0) | the code a tool call ran is coloured unless `theme.callColor` is off and its result is one grey tone unless `theme.resultColor` is on, each side one tone with no colour when off (`result_paint::a_fresh_config_colours_a_call_and_greys_its_result`, `result_paint::the_call_and_the_result_are_coloured_apart`, T0)
raise: crate tui +1, tests +10
cut: crates/tui/src/theme_file.rs | let both = config.and_then(|config| config.tool_color) != Some(false); | the two-sided default replaced it, and a result is grey unless its own switch turns colour on
cut: docs/guide/customize.md | **Tool cards.** Two switches, both on unless set to `false`. `theme.callColor` colours the | rewritten for the grey result default
---

A tool card's result is one grey tone out of the box, and the call above it keeps its colour. The
two switches D774 added are unchanged in shape: `theme.callColor` still decides the code a call
ran, `theme.resultColor` still decides what came back, and a side that is off holds no colour at
all, neither the program's nor the language's nor a path's. What changes is the shipped default of
the second one, which was coloured and is now grey.

`Theme::carded` reads the two switches in one place, so the config resolution is now three lines
of one expression each: the side's own setting, the result also reading `theme.toolColor`, the
older single switch, and then the shipped default, which is on for the call and off for the
result. The old switch reaches the result only: on it colours the call too, off it leaves the call
its own colour. A
config that sets nothing gets a coloured call and a grey result. A config that sets
`theme.toolColor` to false still gets a grey result under a coloured call, and one that sets
`theme.toolColor` to true gets both coloured.

The console's settings pane showed both rows as on and now shows "Tool result colour" off and
"Tool card colour (both)" off, which is what a config with neither key set actually draws. Turning
either one on writes it and takes effect on the next console start, as before.
