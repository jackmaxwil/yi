---
issue: Closes #2467
raise: crate acp +26, tests +2
---
The SDK half of lent tools and the first child verbs. Merging the turn record (#2471) into the
host verbs (#2480) took crates/acp/src/lib.rs past its 1000-line ceiling, so the prompt handler
moved whole into the turn module, whose schema prompt it submits (+9 lines of impl and imports),
and the daemon's test request builder names the host verbs' `blocking` field (+1 test line).
Merging lent tools (#2483) on top took crates/acp/src/daemon.rs past the same ceiling, so the
turn record's request bookkeeping (its opt-in, the shared opt-in kept on, a schema prompt's
session, and noting the schema prompt the worker took) moved whole into the daemon's turns
module (+16), and the same test builder names `lends` (+1 test line).
