---
raise: tests +181, crate acp +2, crate cli +3, crate console +180, crate runtime +64
growth: +249 the pane map and reuse, scrollback window, yolo tool filtering and cached picker; weighed deleting the old per-handoff pane allocation and the live discovery call, and kept the daemon protocol unchanged
---

Yolo sessions no longer offer a hand-off, and a `handoff: true` call runs as ordinary bash. A hand-off pane is reused after its shell exits, and a second live hand-off for one session is refused instead of adding another pane. The console applies its pinned mode to new and resumed sessions, and reading deep scrollback no longer underflows the terminal grid.

The ACP model picker now reads cached models only. A slow dynamic provider can no longer hold up `session/new`, `session/list`, or any request behind them on a worker's request loop.
