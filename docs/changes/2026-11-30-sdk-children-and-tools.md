---
issue: Closes #2467, Refs #2453
raise: crate acp +26, tests +2
shares: #2489 both change crates/acp/src/lib.rs, crates/cli/tests/acp_protocol.rs and crates/types/src/acp.rs through the turn-record, host-verb and lent-tool branches merged here; that pull request lets a pane opened mid-turn steer the running turn, this one adds nothing of its own to those files beyond the merge's seam moves
cut: none crates/acp/src/daemon.rs
cut: none crates/acp/src/daemon/pending.rs
cut: none crates/acp/src/lib.rs
cut: none python/yi_sdk/gen_wire.py
---
The SDK offers a session's children and lends it the program's own functions. `Session.run`,
`wait`, `result`, `status`, `list_subagents` and `interrupt`, in both twins, are the kernel's `rlm`
verbs by the same names and keywords, sent over `_yi/host`: `run` takes exactly the keywords
`RLM_RUN_KWARGS` lists (generated into `yi_sdk._wire` from the Rust definition, never retyped) and
refuses any other before sending; `wait`'s `timeout` seconds become `timeout_ms` and the host's
`clamped` comes back; `result` takes `schema=` as `ask` does and `timeout=` as the kernel does. The
replies are classes generated from schemas.lock (`HostSpawnReply`, `HostWaitReply`,
`HostResultReply`, `HostMember`, `HostSubagent`, `HostInterruptReply`), and every generated class
now reads by key as by attribute, as the kernel's replies do. A host refusal raises with the host's
own message: `NotYet` for `-32001`, `Failed` for `-32002` and `-32602`, and the new `Busy` (a
`Failed`) for a wait cap's `-32000`. A child's permission ask now reaches `approve=` with
`call.child` its name and `call.tool` read from the ask's title, where it was refused unasked. One
program text runs unchanged through an async session bound as `rlm` and as a kernel cell, with the
same printed result (live_sdk `test_one_program_runs_alike_outside_yi_and_as_a_kernel_cell`); this
is the SDK part of #2453, whose other verbs wait for the host to offer them.

`@yi.tool` turns a function into a lent tool: its name, its docstring and an input schema from its
type hints, refused at decoration where the schema conversion or Yi's name pattern would refuse it,
and `timeout=` as `timeoutMs`. `tools=[...]` on `ask`, `run` and `session` declares them in
`_meta.yi.tools`; the SDK answers `_yi/tool_call` off the reader, on a thread (an async function
awaited in `aio`), a `str` as is and anything else as compact JSON, an exception as a failed result
`TypeName: message`, and the session goes on. Yi checks the arguments and asks the person, so the
program's `approve=` sees a lent call like any other.

Merging the turn record (#2471) into the host verbs (#2480) took crates/acp/src/lib.rs past its
1000-line ceiling, so the prompt handler moved whole into the turn module, whose schema prompt it
submits (+9 lines of impl and imports), and the daemon's test request builder names the host verbs'
`blocking` field (+1 test line). Merging lent tools (#2483) on top took crates/acp/src/daemon.rs
past the same ceiling, so the turn record's request bookkeeping (its opt-in, the shared opt-in kept
on, a schema prompt's session, and noting the schema prompt the worker took) moved whole into the
daemon's turns module (+16), and the same test builder names `lends` (+1 test line).
