---
version: 0.1402.0
issue: Closes #2775
raise: crate runtime +82, crate tui +1, tests +45, comments +2
shares: #2793 the file is changed by #2748, which this branch stacks on, and not by this branch's own commit; whichever lands second merges main
shares: #2791 the file is changed by #2748, which this branch stacks on, and not by this branch's own commit; whichever lands second merges main
shares: #2782 the file is changed by #2748, which this branch stacks on, and not by this branch's own commit; whichever lands second merges main
shares: #2781 the file is changed by #2748, which this branch stacks on, and not by this branch's own commit; whichever lands second merges main
shares: #2778 the file is changed by #2748, which this branch stacks on, and not by this branch's own commit; whichever lands second merges main
ledger+: hosts | `/host <name>` picks the default for its own session only, kept in that session's file so a reopen starts boxes where it last chose (`place::hosts::tests::two_sessions_of_one_worker_each_keep_their_own_default_host`, T0)
---

`/host <name>` now picks where new boxes start for the session that ran it, not for the whole worker. The choice was a process-wide static, and every root runs its sessions in one worker, so `/host build1` in one session moved every other session's boxes to build1. The choice is now a `box_host` custom entry in the session's own file, and the default host is the last one there, so a second session of the same root still starts its boxes on this machine and a reopened session keeps the host it chose. The Hosts card shows the default of the session that drew it.
