---
version: 0.1441.0
growth: +204 the hit-target path reuses the assist painter's own row geometry instead of a second layout; a console-only repaint of the hit map was weighed and rejected because the solo renderer already owns the cap and scroll transform, and the pairs that survive that transform are what a click needs
raise: crate console +105, crate tui +100, tests +128, comments +9
cut: crates/tui/src/render.rs | let bottom_lines: Option<Vec<Line<'static>>> = if let Some(tree) = &app.tree { | the painter now yields the assist labels beside the lines, so that match returns a pair and every arm but the composer's returns an empty label list
ledger+: TUI | in the console a visible composer completion row is a mouse target that focuses its pane and accepts that row through the existing Tab path; the targets are rebuilt on every paint, a scrolled cap keeps each row's place in the offer, and a closed list leaves no live target (`assist::a_click_takes_a_completion_row_and_a_repaint_clears_its_hits`, `assist::a_hit_on_a_scrolled_completion_list_keeps_its_row_index`, `app::mouse::tests::a_completion_row_click_focuses_the_pane_and_takes_the_row`, T0)
---

The console's composer completion list can now be worked with the mouse. Each visible selectable label is a hit target that focuses its pane and accepts that row exactly as Tab accepts the highlighted one. The hit list is cleared and rebuilt on every paint, and a stale or closed-list hit does nothing.

The assist painter now carries `(line, row)` pairs for selectable rows only. The screen cap's leading-row trim and cap note preserve those pairs, so a scrolled list accepts the row that was drawn, not the row that happens to occupy the same screen line. Keyboard acceptance and mouse acceptance share one helper.

Seen red: on the unfixed tree the new tests have no hit list and no `click_assist` entry point, so the mouse row cannot be accepted; the TUI tests fail to compile against that surface and the console test finds no `Hit::Assist` target. The fixture is the existing slash-assist setup in `crates/tui/tests/assist.rs` and the console's `App::make_chat`.