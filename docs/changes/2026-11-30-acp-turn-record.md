---
version: 0.1180.0
decisions: D635
issue: Closes #2460
growth: +1102 the turn record, its request fields and its lost-events count in yi-types (+51); the run-end fold and the error `final` line and the schema answer loop moved out of `yi ask` into yi-runtime so the worker reads a run by the same rule, a schema prompt's run shared with no other prompt, and the mark each run leaves in the log as it ends, with their unit tests (+304 in runtime, against 34 cli lines gone); the run ends kept beside the log in yi-session (+47); in crates/acp the per-client record opt-in, the schema riding its own prompt, the record on the idle update and the ledger that cuts the log at each run's end, the daemon's per-client and per-run filter in its own module and `_yi/stats` (+734, about 350 of them unit tests: the partition of generated logs, a record after lost events, the daemon's filter, parked strip, opt-in ends and dropped schema prompts). Weighed and left out: `_meta.yi.system`, cut because no durable record of a session's system text exists to hold it; waiting for late settled charges, which stalled the session's forwarder up to 32 s on every session's settlements; a second copy of the `final` kind rule in the worker, refused by the duplication gate; keeping the record on every idle update, which would change the frame every existing client reads; and a run token on `AgentEnd`, which would have put the log mark in a wire event sixty constructors build
raise: crate acp +734, crate runtime +304, crate session +47, crate types +51, tests +1265, comments +54
cut: none crates/cli/src/ask.rs
cut: none crates/runtime/src/session.rs
cut: none crates/runtime/src/session/run.rs
cut: none crates/cli/tests/acp_protocol.rs
cut: none crates/cli/tests/custom_providers.rs
shares: #2442 both change crates/runtime/src/lib.rs; that pull request runs kernel recipes, this branch's `run_close` module line sits beside it
shares: #2434 both change crates/acp/src/lib.rs, crates/acp/src/update.rs, crates/acp/tests/acp_wire.rs, crates/cli/tests/acp_protocol.rs and crates/runtime/src/lib.rs; that pull request suggests a next prompt, this one adds the turn record beside it
shares: #2473 both change crates/runtime/src/lib.rs; that pull request fixes the console drive socket path, this branch's `run_close` module line sits beside its edit
shares: #2474 both change crates/acp/src/daemon.rs and crates/runtime/src/lib.rs; that pull request adds local inference engines, this one the daemon's turn record filter
shares: #2475 both change crates/acp/src/daemon.rs and crates/runtime/src/lib.rs; that pull request manages plugins and MCP servers, this one the daemon's turn record filter
decision: an ACP client asks for a run's end record by opening or resuming a session with `_meta.yi.turns: true`, a standing opt-in of that client's attachment, set afresh by each of its opens and ended by its close or detach, or by prompting with `_meta.yi.schema`, which opts that client in for that prompt's own run only (a refused schema opts nobody in); through the daemon only the clients that asked read the record while every other one reads the idle update's old bytes; the idle `state_update` that ends such a run carries `_meta.yi.turn` (`AcpTurn`: `messageIds`, every prompt the run took in order; `end` as `RunEnd`; `kind` with `class` and `message` in the `final` line's vocabulary; the run's `usage`, everything charged to the session after the previous run's end through this run's end, as the run itself marks its end in the log, less every settled row; a schema's `answer` or `answerError` from the checker `yi ask --schema` runs; `eventsDropped` when the reader lost events before the end); a schema rides its own prompt's message and its run never shares a run with another prompt: the schema prompt joins no running run and no later prompt joins its run, while steering, a child's answer, mail and the agent's own wakes join it as they join any run, and its `answer` is the run's final reply checked against the schema; `_yi/stats` answers the session's statistics as `yi rpc`'s `get_session_stats` does | #2460: a client could not learn how a turn ended or what it cost, could not give one prompt a schema, and could read a session's totals only from a resume's last replay frame; an always-on record would have changed the idle frame every existing client reads | drop `turns` and `schema` from `AcpRequestYiMeta`, `crates/acp/src/turn.rs`, `crates/acp/src/daemon/turns.rs`, `AgentSession::submit_alone`, `SessionState::end_run`, the `_yi/stats` arm and `AcpTurn`
ledger+: ACP v2 server | a session opened or resumed with `_meta.yi.turns`, or a prompt carrying `_meta.yi.schema`, gets `_meta.yi.turn` on the idle `state_update` that ends its run: every prompt it took (`messageIds`), `end`, the `final` line's `kind`, the run's `usage` and a schema's `answer` or `answerError` (`acp_protocol::a_turn_record_carries_its_own_usage_and_prompt_and_a_cancel_says_aborted`, `acp_protocol::queued_prompts_share_a_plain_run_and_never_a_schema_run`, `acp_protocol::a_schema_answer_comes_back_as_its_value_and_a_miss_as_its_error`, `acp_protocol::a_steer_during_a_schema_run_joins_it_and_the_record_names_the_prompt_alone`, `acp_protocol::a_host_wake_during_a_schema_run_joins_it_and_the_answer_follows_it`, `acp_protocol::every_open_sets_the_record_opt_in_afresh_even_on_a_built_session`, T2); a client that asked for none reads the idle update's old bytes, alone or beside one that asked through the daemon, and a schema prompt's record reaches its client for that run alone (`acp_protocol::a_client_that_asks_for_no_record_sees_the_idle_update_unchanged`, `serve_daemon::only_the_client_that_asked_reads_a_shared_sessions_turn_record`, `serve_daemon::a_schema_prompt_opts_its_client_in_for_its_own_run_alone`, T2); `_yi/stats` is `yi rpc`'s `get_session_stats` (`acp_protocol::stats_over_acp_equal_what_yi_rpc_says_of_the_session`, T2)
---
An ACP client can learn how a run ended and what it cost, ask one prompt for a typed answer,
and read a session's totals (Closes #2460; with #2458 and the methods change it completes
#2452's turn-end record).

A client that opens or resumes a session with `_meta.yi.turns: true`, or prompts with
`_meta.yi.schema`, gets a record under `_meta.yi.turn` on the idle `state_update` that ends the
run: `messageIds`, every prompt the run took in, oldest first, so each prompt a client sent is
named by exactly one record; `end` (`stop`, `aborted` for a cancelled run, `error`, …); the
`final` line's `kind` with its `class` and `message`; the run's `usage`; and, for a schema,
the matching `answer` or the checker's `answerError`. `yi ask` and the worker share the rule
that reads a run's end (`yi_runtime::run_close`) and the schema checker
(`yi_runtime::schema::answer`). `yi ask --schema` still reads its answer from the streamed text
pieces, as before; the worker reads each reply's final message.

`turns: true` is the only standing opt-in, and it belongs to one client's attachment. In a
worker driven directly, each `session/new` or `session/resume` sets it to what that request
says, so a later plain resume gets no record, and a close or delete ends it. A schema prompt
opts its client in for that prompt's own run only; a schema the worker refuses opts nobody in.
Through the daemon, the daemon keeps the standing opt-in per attached client and ends it when
that client resumes plainly, closes the session or detaches; it keeps each accepted schema
prompt's message id for its client until that run's record arrives; it asks the worker for
records while any attached client stands opted in; and it hands every other client the idle
update with the record taken out, re-encoded in its own key order: the bytes a run nobody asked
about writes. An opt-in lives in the worker that heard it: a resume in another worker, a worker
the daemon replaces, or a daemon restart runs without it until the client sends it again
(`acp_protocol::a_resume_in_another_worker_without_the_opt_in_has_no_record`).

A schema's instruction rides its prompt's own message, so no other prompt or session is told
it. A schema prompt never shares a run with another prompt: it joins no running run and no later
prompt joins its run, so `messageIds` names it alone. Only a prompt sent through `session/prompt`
(`AgentSession::submit_message`) is held back; a steer, a child's answer, mail, a `/queue`
follow-up and the agent's own wakes join a schema run as any run, and `answer` is the run's final
reply checked against the schema. A plain run still takes in the prompts queued behind it.

`usage` is everything charged after the previous run's end through this run's end: each run
marks the log as it ends, before the end is broadcast, and a record reads the rows between two
marks by position, so consecutive records partition the log (a worker's first run counts from
when it opened the session). Every settled row, a cut turn's cost booked after the cut, is left
out of every record and counted by `_yi/stats`, so records plus settled rows equal the
statistics. Nothing waits for late charges; `yi ask` still does before it prints.

A reader that lost events still sends the record, its prompts and schema from admission and its
answer from the reply the run's end carries, marked `eventsDropped`: `end`, `kind` and
`messageIds` may be partial. The daemon ends a schema prompt's entry with its record or its
`_yi/prompt_dropped`, and drops a client's oldest past 64 as a fuse.

`_yi/stats {sessionId}` answers the session's `SessionStats`. A client that sends none of these
fields gets the bytes it got before.

Limits. A session's own system text (`_meta.yi.system`) is left for a follow-up: no durable
record of a session's system text exists — `yi ask --system` is not kept either — so text given
to one worker would be silently lost on a resume in another, or could change after the first
request once the worker had unloaded the session. A schema prompt queued behind a run that is
then cancelled waits, as a plain queued prompt does on main, until a later prompt starts a run,
and runs after it.
