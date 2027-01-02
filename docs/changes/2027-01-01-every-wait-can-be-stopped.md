---
version: 0.1671.0
decisions: D994, D995
issue: #3347
decision: Shutdown ends jobs before it saves kernels: turns stop and new jobs and children are refused, then jobs end, then kernels, children and lanes side by side, all inside the 15 s the daemon gives a worker, which the worker counts itself | An orphan runs for ever; a lost save is told | Swap two steps in `crates/acp/src/shutdown.rs`
decision: A thread is started only where its refusal is handled, and `std::thread::spawn` is refused in `clippy.toml` | The plain form panics when the system has no thread left, which took a worker down with every session in it | drop the row in `clippy.toml`
ledger~: kernel + ipython + rlm() subagents | and the longest idle one first while the host is short of memory or open files | and the longest idle one first while the host is short of memory, open files, processes or threads and no language server at rest is left to end first (`lsp_life::a_short_host_ends_the_servers_that_rest_and_no_other`)
ledger+: kernel + ipython + rlm() subagents | Esc, or the session's close, stops a kernel's start and its restore (`snapshot_e2e::a_restore_that_hangs_stops_on_esc_and_at_the_sessions_end`); a kernel whose connection fails is ended like any other (`kernel_e2e::a_kernel_whose_channel_closes_is_ended`); a child's kernel that dies is started again once from its save (`recursion_e2e::a_childs_kernel_that_dies_once_is_started_again`)
ledger+: daemon (ACP-router supervisor + worker/root) | a worker told to end ends its jobs first, then saves its kernels, and is gone inside the daemon's 15 s (`session_ends::a_worker_told_to_leave_ends_its_jobs_first_and_itself_in_time`)
ledger+: dill snapshot | the restore notice says how old the save is and what ended the last kernel (`snapshot_e2e::a_killed_kernels_successor_says_so`), a save that fails or is held by another process is said by the next cell (`snapshot_e2e::a_save_that_fails_is_said_by_the_next_cell_once`), and the last save has what is left of the worker's time to end
---
A wait you could not stop can now be stopped, and a worker told to leave does so in time and in the right order.

**Shutdown.** A worker told to end stops its turns, takes no new job or child, and ends its jobs first. Kernels, children and lanes end side by side after that, and a clock of the worker's own ends the process before the daemon would kill it. A kernel whose save hangs no longer keeps a job alive past its worker. A job whose output or end could not be read is settled as failed, where it counted as running for good.

**Five waits.** Each of these stops within about a second of Esc or the session's close. Choosing a local model returns at once, and the session moves to it when the engine answers. A resumed session and `yi rpc` still wait for theirs, so that no prompt goes to another model. A kernel's start and the restore of its save stop, and a restore that is not done in 120 s is set aside so that the kernel starts empty. A command with secrets has the normal time limit and ends when its helper loses the Yi that asked. Compaction stops on the turn's own signal and keeps the history as it was. A lane is handed back on a thread of its own, so a pool held by a landing holds up no other session.

**Kernels that die.** A kernel whose connection fails is ended, where a cell used to wait on it for ever. Signal 9 reads "killed, most likely for memory". A child's kernel is started again once from its save, as a session's own is.

**Saves.** The notice after a restore says how old the save is and what ended the kernel before. A save that fails, or one another Yi process holds, is said by the next cell, and a last save that failed is said by the next kernel. The last save has the time the shutdown has left, where it had five seconds.

**A machine that runs short.** Yi also watches processes and threads. Language servers at rest end first, then the worker of a project nobody has used for a minute, which loses nothing either, and only then an idle session or kernel. When no thread can be started, the command, build or server that needed it fails and says so, and the worker lives.
