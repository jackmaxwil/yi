---
version: 0.1178.0
issue: Closes #2484
shares: #2474 both change crates/console/tests/drive.rs; that pull request adds local inference engines and its own drive tests, this one splits one existing test in two
shares: #2475 both change crates/console/tests/drive.rs; that pull request manages plugins and MCP servers from settings and adds its own drive tests, this one splits one existing test in two
raise: tests +17
---
Test-only. The show drive test sent an unknown `_yi/unheard` request right after reading the console's answer to `_yi/show`; when that request was absorbed before the next draw, its `dropped:1` banner took the hint row and the "added Cargo.toml as a tab" flash never reached a frame, so the wait timed out on a loaded runner. The unknown-request refusal now has its own drive test, and the show test sends nothing after its answer. #2484
