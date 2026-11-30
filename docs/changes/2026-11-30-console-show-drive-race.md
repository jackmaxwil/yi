---
issue: Closes #2484
raise: tests +17
---
Test-only. The show drive test sent an unknown `_yi/unheard` request right after reading the console's answer to `_yi/show`; when that request was absorbed before the next draw, its `dropped:1` banner took the hint row and the "added Cargo.toml as a tab" flash never reached a frame, so the wait timed out on a loaded runner. The unknown-request refusal now has its own drive test, and the show test sends nothing after its answer. #2484
