---
version: 0.1181.0
issue: Closes #2468
shares: #2480 both change the acp and types crates and their tests through the turn-record commits this branch stands on; that pull request lets an ACP client call child verbs
shares: #2477 both change docs/sdk.md and yi_sdk's __init__.py and _core.py; that pull request releases yi-sdk to the forge package index, this one reads the turn record
shares: #2446 both change crates/cli/tests/custom_providers.rs through the main merged into the turn-record branch this stands on; that pull request adds a built-in provider
cut: none docs/sdk.md
cut: none python/yi_sdk/src/yi_sdk/__init__.py
cut: none python/yi_sdk/src/yi_sdk/_core.py
cut: none python/yi_sdk/src/yi_sdk/aio.py
cut: none python/yi_sdk/tests/live_daemon.py
cut: none python/yi_sdk/tests/live_sdk.py
cut: none python/yi_sdk/tests/test_frames.py
---
yi-sdk reads a run's end record (Closes #2468). Every session it opens or resumes asks for records
(`_meta.yi.turns`), and a turn ends at the record whose `messageIds` name its prompt, so a program
can prompt a daemon session it joined, beside the person in it or another program. Plain prompts
that arrive while a run is in flight can share that run, and then share its answer and record; a
schema prompt always gets a run of its own. `schema=` on `ask`, `run`, `Session.prompt` and
`Session.start` (and the `aio` twins) sends `_meta.yi.schema` with that prompt; a type it cannot
describe raises `TypeError` before anything is sent. `Answer.value` is the host-checked answer
built as the type named; an answer the schema refuses, a schema Yi refuses, an answer that does not
build, or a schema run that ends with no record ends the turn `error` with the reason on the new
`Answer.error`, which `require()` raises in `Failed`. `Answer.usage` and `cost` come from the
record; the event-stream sum stays only for a binary that sends none. `Answer.events_dropped` counts
events lost mid-run. `Turn.result`, `Session.prompt` and `ask` take `timeout=`, raising
`TimeoutError` that names what the turn waits for: a prompt queued behind a cancelled run waits
until the session's next run, which nothing may start. `stats()` reads `_yi/stats` as the exported
`SessionStats`. `system=` over the daemon now names #2469.
