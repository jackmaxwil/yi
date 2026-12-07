---
version: 0.1284.0
decisions: D769
issue: Refs #2606, Refs #2608
shares: #2596 three added lines in crates/tui/src/app.rs and app/stream.rs for the armed-wait flag, which that agents-table change does not read or write
shares: #2599 three added lines in crates/tui/src/app.rs and app/stream.rs for the armed-wait flag, which that desktop agents-table change does not read or write
raise: crate runtime +40
raise: crate tui +12
raise: crate types +5
raise: tests +241
raise: comments +2
decision: a probe failing the same way ends its watch only after at least five default intervals of it, whatever the watch's own interval, and the wake's reason names the exit code while the error itself rides in the fenced probe output | a count alone ended a 1 s watch on a file that appears half a minute later after 5 s, and stderr in the unfenced reason put shell output beside the wake's own words | drop the interval floor in `watcher::probe_once` and put the stderr line back in the reason
ledger+: TUI | after a `wait` arms a watcher, job or clock and ends the turn, the kitty orb stays in its Waiting state, with no Esc hint, until the next turn, a later call or a fresh session; a wait that failed to arm leaves it at rest (`waits::an_armed_wait_keeps_the_orb_live_until_the_next_turn`, `waits::a_wait_that_failed_to_arm_leaves_the_orb_at_rest`, `waits::an_armed_orb_offers_no_interrupt_and_rests_once_the_session_moves_on`, T0)
ledger+: heartbeats: clock subscriptions | a probe that exits non-zero with the same stderr and no stdout for five probes in a row, and for at least five default intervals, ends the watch as failed and wakes the session with its exit code and its output, and a watcher whose ticks were skipped since its last probe says so in its row (`watcher_e2e::a_probe_failing_the_same_way_every_time_ends_the_watch_with_its_error`, `watcher_e2e::a_watcher_whose_ticks_are_held_says_so_in_its_row`, T0)
---
The terminal UI keeps the orb live while a `wait` holds the session. Before, the orb went to rest the moment the wait ended the turn, so an armed session looked idle and the owner typed "continue" into it in three recent sessions.

A watcher whose probe can never succeed, such as a watch on a log file that does not exist, no longer polls silently to its limit: five identical failures in a row, spanning at least five minutes, end it and wake the session with the probe's output. A watcher whose ticks were skipped since its last probe, as while a turn runs, says so instead of "last probe: pending". `WatcherJob` gains an additive `repeatFailures` counter.
