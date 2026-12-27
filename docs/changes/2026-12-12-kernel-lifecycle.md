---
version: 0.1467.0
decisions: D878
issue: Refs #2927
growth: +224 a kernel idle clock in yi-kernel (cells and host requests), the lifecycle loop with its host measurement and choice in yi-runtime, a race-safe sleep on KernelService, and the worker tick in yi-acp; weighed for deletion and deleted: the fixed session count and its pinned-log loop in resident.rs and KernelService::unsaved, whose one reader was that pin; the real-kernel test moved to crates/runtime/tests so it costs no source lines; the variable that lets a test rig shorten the idle time is the one way the worker journeys can watch an unload without waiting ten minutes
raise: comments +15, tests +185, crate acp +30, crate kernel +27, crate runtime +163, crate types +4
decision: a daemon worker keeps no fixed count of sessions or kernels: an idle kernel whose save holds every name is put to sleep (saved, then stopped) after 10 minutes, and while the host is short of memory (under 20% available) or open files (over 75% of the worker's limit) one more kernel idle at least 60 s is put to sleep every 15 s, a whole save before a partial one and the longest idle first; a kernel is idle only with no cell, no host request and no job of its own running; a session unloads by the same rule once no kernel of its family is awake (replaces D496's limit of eight idle sessions and its pin on a kernel whose snapshot is behind or skipped a name) | one worker held 23 sessions and 36 kernels against the limit of eight, logging that every other one was pinned, until it ran out of its 256 open files; the owner, 2026-12-12: "Why would we put a cap at all? it should automatic lifecycle with cleanup. it should scale automatically to whatever the host can handle", and chose cleanup after idle for whole saves and oldest-first reclaim under shortage even for partial ones | stop spawning `lifecycle::run` in the worker and restore `RESIDENT_MAX` and the unsaved-kernel pin in `crates/acp/src/resident.rs`
ledger+: kernel + ipython + rlm() subagents | a daemon worker puts an idle kernel to sleep, saved first, after 10 minutes when its save holds every name, and the longest idle one first while the host is short of memory or open files; the next cell boots it from its save and the model is told which names came back (`kernel_lifecycle::a_kernel_put_to_sleep_boots_again_from_its_save`, T2)
shares: #2934 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2929 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2926 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others; crates/runtime/src/fetch/mod.rs only widens the family map's lock to the crate; crates/cli/tests/acp_protocol.rs changes only the resident journeys
shares: #2868 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2866 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2865 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2861 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2823 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2822 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2817 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2928 crates/runtime/src/fetch/mod.rs only widens the family map's lock to the crate; crates/cli/tests/acp_protocol.rs changes only the resident journeys
shares: #2924 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call
shares: #2911 crates/runtime/src/session.rs adds one line that enrolls a session's kernel with the lifecycle
shares: #2885 crates/runtime/src/fetch/mod.rs only widens the family map's lock to the crate
shares: #2810 crates/cli/tests/acp_check.rs changes only the test that a checking session is never unloaded
shares: #2940 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2939 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others
shares: #2938 crates/acp/src/lib.rs only swaps the worker loop's select for one helper call; crates/types/src/lib.rs only adds one host-only variable beside the others; crates/runtime/src/fetch/mod.rs only widens the family map's lock to the crate; crates/cli/tests/acp_protocol.rs changes only the resident journeys
cut: crates/acp/src/resident.rs | pub(crate) const RESIDENT_MAX: usize = 8; | the owner ruled out a fixed count: a worker keeps what the host can hold and reclaims by idle time and host shortage
cut: none crates/cli/tests/acp_check.rs
cut: none crates/cli/tests/acp_host.rs
cut: none crates/cli/tests/acp_protocol.rs
---
A daemon worker no longer keeps a fixed number of sessions loaded, and a Python kernel no longer stays running for the life of the worker. A kernel that has run no cell, served no request and started no job for 10 minutes is saved and stopped if its save holds every named variable. The next cell starts it again from that save, and the model is told which names came back. A finished child agent's kernel is cleaned up the same way, so it no longer waits for its parent to delete it.

When the host runs short, the worker frees room by stopping kernels. Short means less than 20% of memory available, or more than 75% of the worker's open-file limit in use. It stops one kernel every 15 seconds, taking whole saves before partial ones and the longest idle first. It leaves alone any kernel used in the last minute. A partial save loses the variables the snapshot could not hold, and the model is told which ones are gone. Without this, macOS would kill processes under memory pressure with no notice.

A session stays loaded while any kernel of its family is awake, and unloads by the same two rules once they are all asleep. The limit of eight loaded sessions is gone. Stopping a kernel still loses its threads, background tasks, open connections, names starting with `_`, and any change to the working directory or environment made inside Python. A recipe that has outlived its cell stays running as long as it keeps making host requests.
