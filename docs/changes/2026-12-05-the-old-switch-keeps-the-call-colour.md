---
version: 0.1310.0
decisions: D787
issue: #2667
decision: `theme.toolColor` is the older switch for the result, and for the call only when it is on: off, it leaves the call its own colour and the result grey, which is what a config written under the one-switch UI meant | a config with `"toolColor": false` came out of this branch with a grey call under a settings row that said "Tool call colour on (default)", and the default flip was invisible because the old switch had already made the result grey | reversible by putting `theme.toolColor` back as the call's fallback in `Theme::carded`, one line
raise: over-cap +1, tests +13, comments +1
ledger+: TUI | the old single switch never greys a call, so a config written before the two switches keeps its call colour while its result stays grey (`result_paint::the_old_single_switch_leaves_the_call_coloured`, T0)
cut: none crates/tui/src/theme_file.rs
cut: none crates/tui/tests/theme_list.rs
cut: none crates/tui/tests/result_paint.rs
---

The owner's `~/.yi/config.json` holds `"theme": { "toolColor": false }`, and with it the branch looked
exactly as it had before the default moved: both sides of every card were grey. `theme.toolColor` is
the switch the one-switch UI wrote, so a user who wanted a grey result turned the whole card grey and
never learned a call had a colour of its own.

The two-switch code then read that old value for both sides, so "off" on the older switch kept
greying the call under a row that said "Tool call colour on (default)", and the new default never
reached the machine. `Theme::carded` now reads the call from `theme.callColor` and the result from
`theme.resultColor`, falling back to the older switch only for the result and only when it is on.

The visible effect on that config: the call heads colour again, the results stay grey, which is what
the owner asked for. The setting that was already correct, and the switch he set, are left alone.
