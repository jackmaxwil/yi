---
issue: Closes #2467
raise: crate acp +9, tests +1
---
The SDK half of lent tools and the first child verbs. Merging the turn record (#2471) into the
host verbs (#2480) took crates/acp/src/lib.rs past its 1000-line ceiling, so the prompt handler
moved whole into the turn module, whose schema prompt it submits (+9 lines of impl and imports),
and the daemon's test request builder names the host verbs' `blocking` field (+1 test line).
