---
version: 0.1457.0
issue: Closes #2948
raise: comments +1, tests +304, crate cli +3, crate console +328, crate runtime +56, crate tui +19
growth: +322 the pane map and reuse once a hand-off is reported, the scrollback window and its clamped offset, cached picker and image previews; weighed deleting the old per-handoff pane allocation, the live discovery call and the raw image document, and kept the daemon protocol unchanged
cut: crates/console/src/pty.rs | while back > 0 { | the per-screen scrollback walk that underflowed the grid past the screen; one bounded window read replaces it
shares: #2817 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2818 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2822 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2823 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2861 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2865 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2866 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2868 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2908 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2911 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2920 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2924 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2926 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2928 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2929 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2935 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2938 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2942 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
shares: #2943 an imported contributor branch touching the same crates; whichever lands second merges main and resolves
---

Yolo keeps the hand-off: because yolo is a permission mode, not an unattended run, a `handoff: true` call still hands the command to the user, and the existing unattended, child, walled, scoped and exits-idle rules still refuse it. A hand-off pane is reused after its shell exits, and a second live hand-off for one session is refused instead of adding another pane. The console applies its started mode to every session it opens, once per session, and reading deep scrollback no longer underflows the terminal grid.

The ACP model picker now reads cached models only. A slow dynamic provider can no longer hold up `session/new`, `session/list`, or any request behind them on a worker's request loop.
