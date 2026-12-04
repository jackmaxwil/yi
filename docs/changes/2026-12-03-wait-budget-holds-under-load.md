---
version: 0.1266.0
issue: Refs #2535
raise: comments +4, tests +6, crate runtime +27
cut: none crates/runtime/src/todo/mirror.rs
cut: none crates/runtime/tests/todo_mirror.rs
---
A clock wait on a plan that keeps changing now stops retrying once its two-second budget is spent, as its error says: no retry starts after the budget. The retry loop judged the budget before its nap (up to 100 ms) and then read and applied again without judging it, so a retry could start after the budget and unblock the row late; on the forge's loaded runner it did, at 2.03 s, and turned an unrelated pull request red. The budget is now judged after the nap, right before the next attempt.

The wait loop is now `todo::mirror::unblock_waiting`, which also returns when its last attempt began, counted from the wait's own start: the budget bounds when attempts start, and only that start shows whether it held, since one read and apply under churn can take tens of milliseconds on a loaded machine. The test asserts that every attempt began within the budget, and that a refusal came at or after it; it no longer asserts on the time the call returned.

The test of that promise no longer races its own setup: it appends every churn row before any churner starts, since a row appended while churners held the plan store's lease starved past its wait (`LeaseHeld`), and it waits for the churners' first writes by their senders closing rather than for five seconds (`Error: Timeout`). Its sibling, which unblocks once the churn stops, waits the same way. The other half of #2535, the reroute test in `reader_retry.rs`, is not touched here.
