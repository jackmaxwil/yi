---
version: 0.1267.0
issue: Refs #2450
raise: tests +10
shares: #2609 both edit crates/cli/tests/daemon_words.rs in different items (that one appends a kernel-cell test, this one the stand-in model and `Rig::asked`); whichever lands second merges main
---
The daemon-words tests count only a session turn's model requests (one carrying tools) when they assert that a spent token budget asked the model nothing more. `a_rebuild_inside_one_launch_keeps_the_budgets_count` went red on the forge's Linux runner because a neighbour session's title, a side call no budget holds by design, reached the stand-in model during the reloaded session's run: the failing log's only `_yi/name` belongs to another session, and the reloaded session's own turn ended `aborted` with no reply, so the budget held and the product did not overrun it. The stand-in now also counts a request before it answers, so a run that went idle has every request it made counted. A title held back 100 ms at the stand-in made the old count fail every run on this Mac; the new count passes under the same delay.

The yi-sdk daemon tests' `yi serve` no longer outlives a test process killed before its cleanup (nextest's slow-timeout ends the run that way): a watchdog in its own session waits for the test process and then kills the daemon's process group, worker included. A test process killed with `SIGKILL` left its daemon running before this change and leaves none after it.
