---
version: 0.1673.0
decisions: D1001, D1002, D1003
issue: #3347
growth: +8441 for the nine stages of the lifecycle plan as one branch: everything Yi starts is noted and ended, every session, worker and server has one way to end, every wait can be stopped, and every store Yi writes has an age; weighed: the per-test-run book, the box sweep at a session's first box, the second list of what a session owes, the pool's helper threads and the old wait for a local model are deleted here; a fixed time limit on every program was refused, since it would end work somebody waits for, and so was leaving the ending to the system, which ends no process group
raise: comments +666
raise: crate acp +2079, crate ai +65, crate browser +45, crate cli +359, crate console +468, crate kernel +214, crate lsp +8
raise: crate mcp-cli +98, crate oauth +66, crate runtime +3745, crate session +22, crate tools +1106, crate tui +131, crate types +32
raise: tests +5857
decision: every program, container and box a Yi starts for a session has a row under `~/.yi/runs` with its number, its group and when it began, which that Yi holds the lock of; any other Yi ends what the rows of a dead one name, and only a program that the number, the start and the group all match, or what is left of its group | a killed worker left its commands, kernels, language servers, debug adapters, page engines and containers running for good, and only a test run was noted; a lock is freed with its holder, while a process number is given out again | delete `yi_tools::runs` and `yi_runtime::runs`; the rows are files nothing else reads
decision: what a `nohup` command leaves running belongs to its chat: it outlives the command, an unload, an upgrade and every Yi, and ends when a person closes or deletes that chat (amends the skill's "runs until you stop it") | nothing else ended it, and a chat that is gone has nobody who knows its number | drop the `left-` rows
decision: a stop signals processes by system call and uses `sh` and `ps` only where they start | at the process limit neither starts, and the tree that filled the machine could not be ended | send through `sh` again
cut: crates/runtime/src/testing/book.rs | home.join(".yi/test-runs") | a test run's folder is a row of `~/.yi/runs` like everything else a host starts
cut: crates/runtime/src/place.rs | fn sweep_once(&self) { | boxes are swept with the other rows as any Yi starts, as a worker ends and every hour, not once a session at its first box
cut: none crates/acp/src/daemon/handover.rs
cut: none crates/acp/src/daemon/peer.rs
cut: none crates/acp/src/daemon/ps.rs
cut: none crates/acp/src/lib.rs
cut: none crates/acp/src/relay.rs
cut: none crates/acp/src/relay/serve.rs
cut: none crates/acp/src/resident.rs
cut: none crates/ai/src/cursor/wire.rs
cut: none crates/ai/src/request.rs
cut: none crates/ai/src/request/pool.rs
cut: none crates/ai/src/request/send.rs
cut: none crates/ai/src/websocket.rs
cut: none crates/browser/src/origin.rs
cut: none crates/cli/src/ask.rs
cut: none crates/cli/src/host.rs
cut: none crates/cli/src/kill.rs
cut: none crates/cli/src/shells.rs
cut: none crates/cli/tests/cli_surfaces.rs
cut: none crates/cli/tests/host_pair.rs
cut: none crates/cli/tests/secret_reads.rs
cut: none crates/cli/tests/serve_handover.rs
cut: none crates/console/src/app/browser.rs
cut: none crates/console/src/client.rs
cut: none crates/console/src/lib.rs
cut: none crates/console/src/pty.rs
cut: none crates/kernel/src/client.rs
cut: none crates/kernel/src/pump.rs
cut: none crates/kernel/src/snapshot.rs
cut: none crates/lsp/src/admission.rs
cut: none crates/lsp/src/server.rs
cut: none crates/mcp-cli/src/stdio.rs
cut: none crates/runtime/src/answer.rs
cut: none crates/runtime/src/browser_host.rs
cut: none crates/runtime/src/debug/link.rs
cut: none crates/runtime/src/discover.rs
cut: none crates/runtime/src/egress.rs
cut: none crates/runtime/src/fetch/transcripts.rs
cut: none crates/runtime/src/goal/mod.rs
cut: none crates/runtime/src/kernel.rs
cut: none crates/runtime/src/kernel/lifecycle.rs
cut: none crates/runtime/src/kernel/registry.rs
cut: none crates/runtime/src/lane/warm.rs
cut: none crates/runtime/src/lease.rs
cut: none crates/runtime/src/lsp_service.rs
cut: none crates/runtime/src/lsp_service/admission.rs
cut: none crates/runtime/src/mail.rs
cut: none crates/runtime/src/node.rs
cut: none crates/runtime/src/place/serve.rs
cut: none crates/runtime/src/post.rs
cut: none crates/runtime/src/retention.rs
cut: none crates/runtime/src/secret.rs
cut: none crates/runtime/src/session.rs
cut: none crates/runtime/src/session/hooks.rs
cut: none crates/runtime/src/session/secrets.rs
cut: none crates/runtime/src/session/toolset.rs
cut: none crates/runtime/src/settings.rs
cut: none crates/runtime/src/task/mod.rs
cut: none crates/runtime/src/testing.rs
cut: none crates/runtime/src/tools/secret.rs
cut: none crates/runtime/tests/draft.rs
cut: none crates/runtime/tests/kernel_lifecycle.rs
cut: none crates/runtime/tests/kernel_sandbox.rs
cut: none crates/runtime/tests/recursion_e2e.rs
cut: none crates/tools/src/jobs.rs
cut: none crates/tools/src/process.rs
cut: none crates/tools/src/process/tree.rs
cut: none crates/tui/src/app.rs
cut: none crates/tui/src/port.rs
cut: none desktop/crates/core/src/wire/client.rs
cut: none desktop/crates/panes/src/changes/pane.rs
cut: none desktop/crates/panes/src/ipython/pane/cell.rs
cut: none desktop/crates/phone/src/start.rs
cut: none desktop/crates/sources/src/browser.rs
cut: none desktop/crates/sources/src/git.rs
cut: none desktop/crates/sources/src/pty.rs
cut: none desktop/crates/ui/src/code/colour.rs
cut: none desktop/crates/ui/src/code/paint.rs
cut: none docs/YI_DESIGN.md
shares: #3344 both change how a kernel, a secret command and a permission ask start and stop; a trial merge conflicts in seven files of crates/runtime, crates/tools and crates/types, and the one that lands second resolves them
shares: #3342 that branch cuts words in panes whose lifetime this one changes; a trial merge is clean
shares: #3284 both add lines to crates/runtime/src/lib.rs, the one conflict of a trial merge, and edit docs/YI_DESIGN.md in different sections
ledger+: daemon (ACP-router supervisor + worker/root) | what a worker that was killed had running, its commands, jobs, checks, kernels, language servers, debug adapters, page engines, containers and boxes, is ended as it dies, at the daemon's next start and every hour; any other `yi` does it as it starts (`tests_wire::a_worker_that_is_killed_leaves_no_run_behind`, `tests_wire::the_next_yi_ends_what_a_killed_one_had`, `container_root::the_container_of_a_killed_yi_is_removed_once_docker_answers`, T2)
---
# What a killed Yi had running is ended

A Yi that was killed left its programs behind: nobody knew their numbers. Now each Yi writes a
file per program it starts under `~/.yi/runs`, and holds that file's lock while it lives. Another Yi
that finds a file with a free lock ends what it names. The daemon looks as a worker ends, at its own
start and every hour; every other `yi` looks as it starts.

A program is ended only when its number, its group and its start all match the file, so one that was
given the number since is left alone. The start is as the system counts it, which setting the clock
does not move, and a file from before the machine started again names nothing. Once the program itself
has gone, what its group still runs is ended in its place. A file that cannot be read is left alone.
Writing a file costs about half a millisecond a command.

The checks of a goal, a plan and a lane are commands too, and end with a killed Yi like any other. The
lane pool used to keep a note of its own for its check and now asks these files.

A server started with `nohup` in a chat still outlives the command and Yi itself, also when Yi is
killed while the command that started it is still noted. It is ended when the chat is closed or
deleted, with one that a child started in the time the close gave it.

A container has a file like a program. A box names the file of the Yi that started it, and is removed
only once that file's lock is free: no clock and no process number says that a Yi has died. A box on
another machine is forgotten only once ssh has reached that machine, where one failed attempt used to
lose it. A model server that Yi started is known by its number and its start, so it is no longer
confused with a program that got its number after a restart.

A stop no longer needs to start a shell, so it works on a machine that has no process to spare.
Channel adapters, the install that warms a lane and the client of a cancelled `rlm.mcp` call are
ended with everything they had started.
