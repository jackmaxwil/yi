---
version: 0.1444.0
issue: Closes #2944
raise: tests +4
shares: #2942 it edits the session-unload tests in crates/cli/tests/acp_protocol.rs, this edits five other tests' spawn flags
shares: #2938 it edits the why test in crates/cli/tests/acp_protocol.rs, this edits five other tests' spawn flags
shares: #2928 it edits the far-client read test in crates/cli/tests/acp_protocol.rs, this edits five other tests' spawn flags
shares: #2926 it edits the why test in crates/cli/tests/acp_protocol.rs, this edits five other tests' spawn flags
---
Five ACP protocol tests that hold a turn open with a bash `sleep` or wait loop now spawn the worker with `--yolo`, as the neighbouring blocking-tool tests already do. Since auto became Run-or-Refuse (0.1437.0), an uncertain command with no classifier configured is refused in about 2 ms, so the turn each test meant to hold ended at once and its mid-turn assertion raced the turn's end: the gate (test) job failed on one or two of them on most PR runs. No product behavior changes.
