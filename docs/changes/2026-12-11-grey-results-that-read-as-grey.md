---
version: 0.1430.0
decisions: D868
decision: a tool result with `theme.resultColor` off is drawn in the palette's muted role, not the quiet chrome tone | the quiet tone is 7.2:1 on TokyoNight Moon's ground, which puts it inside a third of the prose's lightness, and the owner read the card as white instead of grey; muted is 4.6:1, still past WCAG AA, at 41% of the prose's luminance | reversible by returning `Theme::tool_text`'s grey side to `quiet_style`
raise: comments +3
raise: crate tui +10
raise: tests +1
ledger~: TUI | its result is one grey tone unless `theme.resultColor` is on | its result is one grey tone of the palette's muted colour unless `theme.resultColor` is on
---

A tool card's result is grey by default, and it now looks grey. The tone it was drawn in,
`#a9b1d6`, is 7.2:1 on the built-in ground and 68% of the brightness of the prose above it, so on a
TokyoNight Moon terminal a result read as white text with a faint tint: the owner's screenshot of a
live session carries 47758 pixels of that tone, which is what he saw and called white.

`Theme::tool_text` now greys a result side with the palette's muted role, `#828bb8`: 4.6:1 on the
same ground, past WCAG AA, and 41% of the prose's brightness, so a result is visibly quieter than
the prose around it. The card's count chip follows the same tone, since on a grey card a bright
count is the mix of grey and colour the two-sided setting exists to prevent. A coloured card is
unchanged. The readability guard in `result_paint` moves from 7:1 to 4.5:1 with it: the 7:1 bar is
what forced the tone that read as white.

A second defect fell out of it. A card's outcome row is painted as a whole line, and the wrap read
each span and dropped the line's own style, so that row was the one white line left in a grey card.
`wrap::flatten` now carries the line's style into its cells. A bash card still prints its outcome
line and then the same line again as the first row of its body in the verbose view; that
duplication predates this change and is left alone.
