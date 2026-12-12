---
version: 0.1440.0
decisions: D870
raise: crate runtime +2
decision: a model without `readTimeoutSecs` waits 900 s for one read, and a child without one waits the same 900 s (amends D557 and D609) | OpenRelay returned HTTP 200 and headers, then only 285 bytes before Yi disconnected at 60 s on two long turns, while OpenCode gives a streaming response 15 minutes between chunks; the per-model override and the rule that a read timeout is never retried or resent stay unchanged | restore the 60 s root default and the 300 s child default, which restores D557 and D609
ledger~: model read deadline | (default 60 s) | (default 900 s)
ledger~: model read deadline | a child keeps 300 s unless its entry says otherwise | a child keeps 900 s unless its entry says otherwise
cut: none crates/types/src/model.rs
cut: none crates/ai/tests/read_timeout.rs
cut: none crates/runtime/tests/subagent.rs
---
A model that names no `readTimeoutSecs` now waits 900 s for one read, and a child with no such field does the same. This takes the useful part of OpenCode's streaming policy without taking its retry architecture: a slow first token or a thinking pause no longer has to fit in a minute, while an idle stream still ends at a bounded deadline and is never sent twice.

A read that has gone silent is still only interruptible between reads, so an Esc or an interrupt on
a stalled stream now waits up to the new deadline rather than 60 s. The stream's cut flag is read
between events (D163), and one read blocks for the socket deadline, so this change buys the longer
pause at the price of a longer wait to stop one. Bounding that wait means polling the read in
shorter slices, which is its own change.
The change came from two OpenRelay turns whose responses returned HTTP 200 and headers in about 2.5 s, then produced 285 bytes before Yi's 60 s deadline ended them. OpenRelay recorded downstream disconnects. For its upstream investigation the request ids are `fba026c6-c357-4854-9ffb-bc81c251a268` and `56d24cf7-398f-46dc-83bb-a3451aa7e55c`; a local 900 s override on the model is the workaround until this default ships.