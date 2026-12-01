---
version: 0.1196.0
issue: Closes #2495
cut: none crates/runtime/tests/worker_prompt.rs
---
Test-only. Workers receive `get_context` by default since the context-packet overhaul, whose decision grants it to the worker role on purpose, but the worker prompt test still expected the four tools a worker had before, so main failed that test. The test now expects `get_context` after `grep`, the order the worker role lists. #2495
