---
version: 0.1378.0
issue: Refs #2369
ledger+: desktop app | it draws on the Rune fork rebased onto upstream `f879114b5`, whose pacing holds 120 Hz for frames well under a refresh, a busy Mac's `Fair` thermal state included (`display_link_machine::tests::frames_well_under_a_refresh_keep_every_120hz_tick_whatever_their_submit_time`, `just feel-live`, T0)
---
Yi Desktop now runs on the owner's Rune fork rebased onto upstream Rune `dev@f879114b5` (2026-12-08), 2,300 commits newer than the `4a2e4379` it was built on. Three of the fork's four patches were already fixed upstream and are gone; the titlebar fix (a second stroke on the title bar drags again rather than zooming the window) is kept. Upstream dropped `rune-luau`, the Luau engine script panes ran on, for a JavaScript one, which plugin panes now use (`2026-12-08-desktop-plugin-panes-javascript.md`).

Two pacing fixes in the fork make scrolling, the sidebar and a streaming answer hold 120 frames a second on a 120 Hz MacBook. Upstream halved every frame no input steered while macOS reported `Fair` thermal pressure, which a busy Mac does for hours, so a streaming answer drew at exactly 60. And a tick that came within 2 ms of the last frame's submit was refused, so a frame over 6.3 ms, or a shorter one whose wake ran late on a loaded Mac, was followed by a 16.7 ms gap. On the same machine, alternating runs of `just feel-live` with 306 threads went from 83 to 85 frames a second in the sidebar and 92 to 96 in a streaming answer on the old pin to 116 in both.

A Markdown paragraph still breaks a path, hash or URL longer than its line: upstream made that an option, `Markdown::wrap_anywhere`, and every Markdown the app shows turns it on.
