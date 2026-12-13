---
issue: Closes #2948
raise: tests +284, crate cli +3, crate console +301, crate runtime +56, crate tui +19
growth: +295 the pane map and reuse, scrollback window, cached picker and image previews; weighed deleting the old per-handoff pane allocation, the live discovery call and the raw image document, and kept the daemon protocol unchanged
cut: crates/console/src/pty.rs | while back > 0 { | the per-screen scrollback walk that underflowed the grid past the screen; one bounded window read replaces it
---

Yolo keeps the hand-off: because yolo is a permission mode, not an unattended run, a `handoff: true` call still hands the command to the user, and the existing unattended, child, walled, scoped and exits-idle rules still refuse it. A hand-off pane is reused after its shell exits, and a second live hand-off for one session is refused instead of adding another pane. The console applies its started mode to every session it opens, once per session, and reading deep scrollback no longer underflows the terminal grid.

The ACP model picker now reads cached models only. A slow dynamic provider can no longer hold up `session/new`, `session/list`, or any request behind them on a worker's request loop.
