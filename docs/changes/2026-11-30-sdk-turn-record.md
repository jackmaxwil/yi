---
issue: Closes #2468
cut: none docs/sdk.md
cut: none python/yi_sdk/src/yi_sdk/__init__.py
cut: none python/yi_sdk/src/yi_sdk/_core.py
cut: none python/yi_sdk/src/yi_sdk/aio.py
cut: none python/yi_sdk/tests/live_daemon.py
cut: none python/yi_sdk/tests/live_sdk.py
cut: none python/yi_sdk/tests/test_frames.py
shares: #2473 both change crates/runtime/src/lib.rs through the turn-record commits this branch stands on; that pull request fixes the console drive socket path
shares: #2474 both change crates/acp/src/daemon.rs and crates/runtime/src/lib.rs through the turn-record commits this branch stands on; that pull request adds local inference engines
shares: #2475 both change crates/acp/src/daemon.rs and crates/runtime/src/lib.rs through the turn-record commits this branch stands on; that pull request manages plugins and MCP servers from settings
---
yi-sdk reads a run's end record (Closes #2468). Every session it opens or resumes asks for records
(`_meta.yi.turns`), and a turn ends at the record whose `messageIds` name its prompt, so a program
can prompt a daemon session it joined, beside the person in it or another program, and each turn
ends at its own record. `schema=` on `ask`, `run`, `Session.prompt` and `Session.start` (and the
`aio` twins) sends `_meta.yi.schema` with that prompt; `Answer.value` is the host-checked answer
built as the type named, and an answer the schema refuses ends the turn `error` with the host's
reason on the new `Answer.error`, which `require()` raises in `Failed`. `Answer.usage` and `cost`
come from the record; the event-stream sum stays only for a binary that sends none. `stats()`
reads `_yi/stats` as the generated `SessionStats`. `system=` over the daemon now names #2469.
