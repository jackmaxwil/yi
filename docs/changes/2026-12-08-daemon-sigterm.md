---
version: 0.1362.0
issue: Closes #2762
raise: crate acp +101, tests +218, comments +9
cut: none crates/cli/tests/acp_protocol.rs
shares: #2781 its lib.rs, acp_protocol.rs and YI_DESIGN.md hunks sit hundreds of lines from this branch's, which touch only run_acp's input loop and exit, the hang-up test and the tokio row
shares: #2778 both add a module line to crates/cli/tests/integration.rs, twelve lines apart
shares: #2748 its YI_DESIGN.md hunks are in sections 2 and 8; this branch edits only the tokio row of 18.3
shares: #2741 its daemon.rs and lib.rs hunks are outside run_daemon's loop exit and run_acp's input loop and exit, the only places this branch edits; its acp_protocol.rs and YI_DESIGN.md hunks are a thousand lines away
shares: #2740 its lib.rs hunks are in the prompt path near line 550, far from run_acp
shares: #2736 its lib.rs hunks end at line 783, above run_acp's input loop; its tests and YI_DESIGN.md hunks are far from this branch's
shares: #2729 its YI_DESIGN.md hunks are in section 2; this branch edits only the tokio row of 18.3
shares: #2697 its daemon.rs and lib.rs hunks are in request handling, far from the shutdown and signal paths
shares: #2692 its daemon.rs and lib.rs hunks are in request handling, far from the shutdown and signal paths
shares: #2691 its one lib.rs hunk is near line 668, above run_acp
shares: #2688 its Cargo.toml line sits two lines below the tokio line, its integration.rs module line two lines above this branch's, its YI_DESIGN.md and lib.rs hunks apart from the tokio row and run_acp
shares: #2660 its YI_DESIGN.md hunks are in sections 3, 7 and 13; this branch edits only the tokio row of 18.3
ledger+: daemon (ACP-router supervisor + worker/root) | SIGTERM or SIGINT stops `yi serve` as `_yi/shutdown` does: it takes no new prompts, closes its clients and each worker's input, waits up to 15 s for the workers to settle, kills any still running, and exits 0; a second signal ends the wait at once and exits 128 plus the signal's number; a worker on SIGTERM or SIGINT settles as a closed input settles it, refusing an open ask, flushing its kernels and tearing down its lanes, then exits 0 (`serve_signals::a_sigterm_mid_turn_settles_the_daemon_and_exits_0`, `serve_signals::a_second_sigterm_stops_a_settling_daemon_at_once`, `acp_protocol::a_sigterm_settles_a_worker_with_an_ask_open`, `serve_signals::a_second_sigint_stops_a_settling_daemon_at_once`, `acp_protocol::a_sigint_settles_a_worker_with_an_ask_open`)
---
`yi serve` and its workers now stop cleanly on SIGTERM, the signal a service manager such as launchd or systemd stops a service with, and on SIGINT. The daemon does what `_yi/shutdown` does: it takes no new prompts, closes its clients, and closes each worker's input so the worker settles its kernels and lanes; it waits up to 15 seconds for them, kills any worker still running, and exits 0. A second signal ends that wait at once and exits with 128 plus the signal's number. `_yi/shutdown` now lets workers settle the same way instead of killing them. A `yi acp` worker on SIGTERM or SIGINT ends as it does when its input closes, and now flushes each session's kernel before it exits. A worker stopped while a model request was still unanswered used to stay alive forever on that request; it now gives such a request two seconds and exits without it. Signal handling is tokio's `signal` feature, declared on the workspace dependency; `zeromq` already compiled it in through tokio's `full` feature, so it adds no crate and no dependency code to the build.
