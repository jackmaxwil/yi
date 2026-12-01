---
issue: Closes #2467, Refs #2453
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
`Failed`) for a wait cap's `-32000`. A child's permission ask now reaches `approve=`, where it was
refused unasked: the ask carries no tool or arguments for a child, so `call.child` is its name,
`call.args` is empty, and `call.tool` is read from a title of Yi's `<tool> requires permission`
or is None, never a guessed name; a None answer still refuses, and a child's ask no longer takes
a root's pending call id that shares its title. A keyword meant for the other `run` (a child's on
`yi.run`, a root's on `Session.run`) is refused naming the one that takes it. One
program text runs unchanged through an async session bound as `rlm` and as a kernel cell, with the
same printed result (live_sdk `test_one_program_runs_alike_outside_yi_and_as_a_kernel_cell`); this
is the SDK part of #2453, whose other verbs wait for the host to offer them.

`@yi.tool` turns a function into a lent tool: its name, its docstring and an input schema from its
type hints, refused at decoration where the schema conversion or Yi's name pattern would refuse it,
and `timeout=` as `timeoutMs`. `tools=[...]` on `ask`, `run` and `session` declares them in
`_meta.yi.tools`; the SDK answers `_yi/tool_call` off the reader, each call on a daemon thread of
its own (an async function awaited in `aio`), a `str` as is and anything else as compact JSON, an
exception as a failed result `TypeName: message`, and the session goes on. In `aio` a plain
function no longer runs on the loop's executor, whose threads `asyncio.run` joins at exit: a tool
still running past its timeout held the program's exit until it returned. Yi checks the arguments
and asks the person, so the program's `approve=` sees a lent call like any other; docs/sdk.md says
the function runs in the program's process on the model's arguments and must validate them.

Two races the live suite lost under load. Yi writes a prompt's reply after submitting its run, so
the run's first permission ask, and the ask's own tool-start and permission events, can reach the
SDK before the reply: `approve=` was then skipped and the call refused as tied to no call of this
session. The SDK now reads on until its own unqueued prompt's run has begun and the asked call is
known. And the timeout test waited 0.3 s for a prompt's reply it assumed had come; it now waits for
the turn's first event, which only follows the reply.
