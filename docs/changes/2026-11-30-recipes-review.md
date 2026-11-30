---
version: 0.1174.0
issue: Refs #2416, Refs #2422
cut: none python/yi_runtime/src/yi/recipes/atoms.py
cut: none python/yi_runtime/src/yi/recipes/tasks.py
cut: none crates/runtime/src/prompts/doctrine.md
growth: +181 the remaining Rust source growth beyond the +268 already memoed, including configured tree checks, repository startup, root read hints, and planned-proof approval with its test; weighed deleting approval (rejected because planned commands come from untrusted repository text) and adding a separate program wake path (not added because the job report hook is reused)
raise: crate cli +5, crate runtime +432, crate types +12, tests +948, comments +18
---
Investigations track successful shards even when a whole file was split into ranges, so failed pieces are retried and excluded from the read list. Planned proof commands require a person's approval before they run, including in yolo mode; a rejected or headless proof gets no writer. The locate test uses the shared World fetch.

The phase checklist in the root prompt is condensed to fit the request-prefix budget while retaining its checks.
