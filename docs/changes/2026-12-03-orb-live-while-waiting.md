---
issue: Refs #2606, Refs #2608
shares: #2596 three added lines in crates/tui/src/app.rs and app/stream.rs for the armed-wait flag, which that agents-table change does not read or write
shares: #2599 three added lines in crates/tui/src/app.rs and app/stream.rs for the armed-wait flag, which that desktop agents-table change does not read or write
raise: crate runtime +38
raise: crate tui +6
raise: crate types +5
raise: tests +140
raise: comments +2
ledger+: TUI | after a `wait` arms a watcher, job or clock and ends the turn, the orb stays in its Waiting state until the next turn starts instead of dropping to rest, and a wait that failed to arm leaves it at rest (`waits::an_armed_wait_keeps_the_orb_live_until_the_next_turn`, `waits::a_wait_that_failed_to_arm_leaves_the_orb_at_rest`, T0)
ledger+: heartbeats: clock subscriptions | a probe that exits non-zero with the same stderr and no stdout five probes in a row ends the watch as failed and wakes the session with that error, and a watcher whose ticks are held behind a running turn says so in its row (`watcher_e2e::a_probe_failing_the_same_way_every_time_ends_the_watch_with_its_error`, `watcher_e2e::a_watcher_whose_ticks_are_held_says_so_in_its_row`, T0)
---
The terminal UI keeps the orb live while a `wait` holds the session. Before, the orb went to rest the moment the wait ended the turn, so an armed session looked idle and the owner typed "continue" into it in three recent sessions.

A watcher whose probe can never succeed, such as a watch on a log file that does not exist, no longer polls silently to its limit: five identical failures in a row end it with the error as the reason. A watcher armed during a turn shows that its ticks are held instead of "last probe: pending". `WatcherJob` gains an additive `repeatFailures` counter.
