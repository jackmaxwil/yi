---
version: 0.1270.0
issue: Refs #2535
raise: comments +2, crate runtime +38, crate types +4, tests +43
shares: #2547 both edit crates/cli/tests/acp_host.rs (#2547 one line near 1512, this `spawn` near 29 and a test appended at the end); whichever lands second merges main
shares: #2631 both edit crates/cli/tests/daemon_words.rs (#2631 appends tests after `a_served_workers_bash_holds_no_served_mark` near 934; this edits that test's probe and doc); whichever lands second merges main
shares: #2609 both edit crates/cli/tests/daemon_words.rs (#2609 appends a test near 934; this edits the test above it); whichever lands second merges main
shares: #2609 also edits crates/cli/tests/acp_host.rs (imports near 9, tests near 3167 and appended near 4508; this `spawn` near 29 and a test appended at the end); whichever lands second merges main
shares: #2594 both edit crates/types/src/lib.rs (#2594 consts after `USER_AGENT` near 33; this the host-only variables near 20); whichever lands second merges main
shares: #2596 both edit crates/types/src/lib.rs (#2596 a module line near 44; this the host-only variables near 20); whichever lands second merges main
shares: #2599 both edit crates/types/src/lib.rs (#2599 a module line near 56; this the host-only variables near 20); whichever lands second merges main
shares: #2625 both edit crates/types/src/lib.rs (#2625 module lines near 44 and 80; this the host-only variables near 20); whichever lands second merges main
shares: #2626 both edit crates/types/src/lib.rs (#2626 module lines near 56 and 92; this the host-only variables near 20); whichever lands second merges main
---
Tests that start a session or a child through the real binary are no longer refused because the machine running them is busy. Admission still judges each new child or lane by the host's load, memory and disk; a test now hands it the reading instead of letting it read the live host.

The reading travels in `YI_HOST_SAMPLE` (`cpus=8 load=200`, with `mem`, `disk` and `disk_size` in KiB optional; a part left out is not read, and a misspelt or unparsable value leaves the live reading in force). Whoever starts `yi` may set it: the test rigs do, through the one place every Rust test spawns the binary (`yi_command`) and the SDK tests' `scratch.py`, and a daemon and its workers inherit it from whoever started them. It never reaches code the model runs: it is one of the host-only variables every child Yi builds drops (bash and every other command through `yi_tools::command`, the kernel, MCP servers), so a model, a script or a pull request's code running under Yi cannot set or read it. An in-process test's fixed sample still wins over it.

Admission's own behaviour is tested without a quiet machine: a new test spawns `yi acp` with a reading of one processor at a load of 4000, the limit, and its first child is admitted; at 4001 it is refused with `load average x1000 (1 minute) is 4001, needs at most 4000 with 1 live`. A served worker's bash is checked to see neither the served mark nor the reading.
