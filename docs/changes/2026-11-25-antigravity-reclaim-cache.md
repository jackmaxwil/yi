---
version: 0.1140.0
issue: Closes #2401
raise: crate ai +20, crate runtime +63, tests +66
---

Classify `cloudcode` as `Engine::Prefix` in `crates/ai/src/breakpoints.rs` so `cache_miss` no
longer treats Antigravity as a write-billed OpenRouter `Snapshot` route, and price `rewritten`
over the full message history in `crates/runtime/src/reclaim.rs` for `cloudcode` and
`Engine::Snapshot` routes so hot-cache `breakeven` cuts stop invalidating Antigravity's entire
message cache back to the system+tools prefix while expired cuts continue to run.
