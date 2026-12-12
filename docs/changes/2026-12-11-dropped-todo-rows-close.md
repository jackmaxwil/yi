---
version: 0.1431.0
ledger~: todo tool + loop coupling | rendered in the TUI and console HUD and the environment block | rendered in the TUI and console HUD and the environment block; the panel spends at most two rows on dropped steps, for five seconds after the list moved, then one count row naming `/plantree`
raise: crate tui +146, tests +273, comments +5, crate console +4
---
The plan panel above the composer drew a row and its reason for every dropped step, so a model closing a batch of steps in one call filled the screen with bookkeeping the person did not ask for, and the rows stayed until the plan's other steps finished. A dropped step now keeps its row for five seconds after the todo list last moved, at most two of them, with a `[…]` row naming what was kept, the cap and `/plantree`, the read-only panel that lists every step including the struck ones. After the window the rows go and one row stands: `[…] 0 of 5 dropped · closed after 5s · /plantree`. The window is the app's clock, never a wire field, and the frame scheduler wakes for its end, so the panel closes with no key pressed; a list replayed at startup has no window open and draws the count alone.

The `todos` scene waited on a row that the panel stopped drawing in December (`run the greeter (dropped)`), so it timed out on `main` before this change; its wait now names the row the panel draws. It gains a `drops` snap of the rows while they are news, and `drops-close` plays a five-step bulk drop on a real clock to prove the close lands without input.
