---
issue: Closes #2460
growth: +695 the turn record and its request fields in yi-types (+55); the run-end fold and the schema answer loop moved out of `yi ask` into yi-runtime so the worker reads a run by the same rule, and the run a schema prompt takes alone (+216 in runtime, against 73 cli lines gone); a run's span in the log and the usage between two marks less the rows a caller skips, in yi-session (+45); in crates/acp the per-client record opt-in and per-session system text, the schema riding its own prompt, the record on the idle update, the daemon's per-client filter in its own module and `_yi/stats` (+452, 119 of them the unit tests of the late-charge rule and the daemon's filter). Weighed and left out: waiting for late settled charges, which stalled the session's forwarder up to 32 s on every session's settlements; a second copy of the `final` kind rule in the worker, refused by the duplication gate; and keeping the record on every idle update, which would change the frame every existing client reads
raise: crate acp +452, crate runtime +216, crate session +45, crate types +55, tests +1034, comments +35
cut: none crates/cli/src/ask.rs
cut: none crates/runtime/src/session.rs
cut: none crates/runtime/src/session/run.rs
cut: none crates/cli/tests/acp_protocol.rs
shares: #2442 both change crates/runtime/src/lib.rs; that pull request runs kernel recipes, this branch's `run_close` module line sits beside it
shares: #2434 both change crates/acp/src/lib.rs, crates/acp/src/update.rs, crates/cli/tests/acp_protocol.rs and crates/runtime/src/lib.rs; that pull request suggests a next prompt, this one adds the turn record beside it
decision: an ACP client asks for a run's end record by opening or resuming a session with `_meta.yi.turns: true`, or by prompting with `_meta.yi.schema`; the opt-in belongs to that client's attachment, set afresh by each of its opens and ended by its close or detach, and through the daemon only the clients that asked read the record while every other one reads the idle update's old bytes; the idle `state_update` that ends such a run carries `_meta.yi.turn` (`AcpTurn`: `messageIds`, every prompt the run took in order; `end` as `RunEnd`; `kind` with `class` and `message` in the `final` line's vocabulary; the run's own `usage` up to its end by the `mark`/`usage_since` rule, settled rows excluded; a schema's `answer` or `answerError` from the checker `yi ask --schema` runs); a schema rides its own prompt's message and that prompt runs alone; `session/new`, and `session/resume` before the session's first request in the worker, take the session's own system text under `_meta.yi.system`, a later resume naming it is refused; `_yi/stats` answers the session's statistics as `yi rpc`'s `get_session_stats` does | #2460: a client could not learn how a turn ended or what it cost, could not give one session its own system text or one prompt a schema, and could read a session's totals only from a resume's last replay frame; an always-on record would have changed the idle frame every existing client reads | drop `turns`, `system` and `schema` from `AcpRequestYiMeta`, `crates/acp/src/turn.rs`, `crates/acp/src/daemon/turns.rs`, `AgentSession::submit_alone`, the `_yi/stats` arm and `AcpTurn`
ledger+: ACP v2 server | a session opened or resumed with `_meta.yi.turns`, or a prompt carrying `_meta.yi.schema`, gets `_meta.yi.turn` on the idle `state_update` that ends its run: every prompt it took (`messageIds`), `end`, the `final` line's `kind`, the run's own `usage` and a schema's `answer` or `answerError` (`acp_protocol::a_turn_record_carries_its_own_usage_and_prompt_and_a_cancel_says_aborted`, `acp_protocol::queued_prompts_share_a_plain_run_and_never_a_schema_run`, `acp_protocol::a_schema_answer_comes_back_as_its_value_and_a_miss_as_its_error`, `acp_protocol::every_open_sets_the_record_opt_in_afresh_even_on_a_built_session`, T2); a client that asked for none reads the idle update's old bytes, alone or beside one that asked through the daemon (`acp_protocol::a_client_that_asks_for_no_record_sees_the_idle_update_unchanged`, `serve_daemon::only_the_client_that_asked_reads_a_shared_sessions_turn_record`, T2); `_meta.yi.system` gives one session its own system text until its first request, through the worker and the daemon (`acp_protocol::a_sessions_system_text_reaches_it_and_no_other_session`, `acp_protocol::a_resume_sets_system_text_until_the_first_request_and_is_refused_after`, `serve_daemon::the_daemon_carries_a_sessions_system_text_and_turn_record_to_that_session_alone`, T2); `_yi/stats` is `yi rpc`'s `get_session_stats` (`acp_protocol::stats_over_acp_equal_what_yi_rpc_says_of_the_session`, T2)
---
An ACP client can learn how a run ended and what it cost, give a session its own system text,
ask one prompt for a typed answer, and read a session's totals (Closes #2460; with #2458 and
the methods change it completes #2452's turn-end record).

A client that opens or resumes a session with `_meta.yi.turns: true`, or prompts with
`_meta.yi.schema`, gets a record under `_meta.yi.turn` on the idle `state_update` that ends the
run: `messageIds`, every prompt the run took in, oldest first, so each prompt a client sent is
named by exactly one record; `end` (`stop`, `aborted` for a cancelled run, `error`, …); the
`final` line's `kind` with its `class` and `message`; the run's own `usage`; and, for a schema,
the matching `answer` or the checker's `answerError`. `yi ask` and the worker share the rule
that reads a run's end (`yi_runtime::run_close`) and the schema checker
(`yi_runtime::schema::answer`).

The opt-in belongs to one client's attachment. In a worker driven directly, each `session/new`
or `session/resume` sets it to what that request says, so a later plain resume gets no record,
and a close or delete ends it. Through the daemon, the daemon keeps it per attached client, ends
it when that client closes the session or detaches, asks the worker for records while any
attached client wants them, and hands every other client the idle update with the record taken
out, re-encoded in its own key order: the bytes a run nobody asked about writes.

A schema's instruction rides that prompt's own message, after its text, so the transcript shows
it and no other prompt or session is told it. A prompt naming a schema runs alone: it never
joins a running run, it waits and starts its own, and no later prompt joins it. A run without a
schema still takes in the prompts queued behind it, and its record names all of them.

`usage` is what the run billed up to its end, by the `mark`/`usage_since` rule `yi ask` uses,
between the run's first and last message in the session log, so a run queued behind it is never
counted. Nothing waits for late charges: a cut turn's settled cost lands seconds later on a row
that names no run, so no record counts it, and `_yi/stats` does. `yi ask` still waits for them
before it prints.

`_meta.yi.system` on `session/new`, or on a `session/resume` in a worker where the session has
not yet sent a request, takes the slot `--system` fills, for that session only; blank text counts
as absent and a resume that omits it leaves the text as it was. Once the session's first request
has fixed its system prompt in that worker, a resume naming `system` is refused (`-32602`) and
the text it had stays. Neither another session of the worker, a child the session spawns, nor a
`_yi/fork` of it gets the text or the opt-in. Both live in the worker that heard them: a resume in
another worker, a worker the daemon replaces, or a daemon restart runs without them until the
client sends them again (`acp_protocol::a_resume_in_another_worker_without_the_fields_has_no_system_text_or_record`,
`acp_protocol::a_child_never_inherits_its_parents_system_text`). `_yi/stats {sessionId}` answers
the session's `SessionStats`. A client that sends none of these fields gets the bytes it got
before.
