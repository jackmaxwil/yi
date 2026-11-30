---
issue: Closes #2460
growth: +903 the turn record and its request fields in yi-types (+47); the run-end fold and the schema answer loop moved out of `yi ask` into yi-runtime so the worker reads a run by the same rule, the run a schema prompt takes alone against prompts and steering, with its unit tests (+266 in runtime, against 26 cli lines gone); a run's share of the log by the previous run's last message, in yi-session (+58); in crates/acp the per-client record opt-in, the schema riding its own prompt, the record on the idle update, the daemon's per-client and per-run filter in its own module and `_yi/stats` (+558, about 260 of them the unit tests of the usage invariant and the daemon's filter, parked strip and opt-in ends). Weighed and left out: `_meta.yi.system`, cut because no durable record of a session's system text exists to hold it; waiting for late settled charges, which stalled the session's forwarder up to 32 s on every session's settlements; a second copy of the `final` kind rule in the worker, refused by the duplication gate; and keeping the record on every idle update, which would change the frame every existing client reads
raise: crate acp +558, crate runtime +266, crate session +58, crate types +47, tests +1166, comments +42
cut: none crates/cli/src/ask.rs
cut: none crates/runtime/src/session.rs
cut: none crates/runtime/src/session/run.rs
cut: none crates/cli/tests/acp_protocol.rs
shares: #2442 both change crates/runtime/src/lib.rs; that pull request runs kernel recipes, this branch's `run_close` module line sits beside it
shares: #2434 both change crates/acp/src/lib.rs, crates/acp/src/update.rs, crates/cli/tests/acp_protocol.rs and crates/runtime/src/lib.rs; that pull request suggests a next prompt, this one adds the turn record beside it
decision: an ACP client asks for a run's end record by opening or resuming a session with `_meta.yi.turns: true`, a standing opt-in of that client's attachment, set afresh by each of its opens and ended by its close or detach, or by prompting with `_meta.yi.schema`, which opts that client in for that prompt's own run only (a refused schema opts nobody in); through the daemon only the clients that asked read the record while every other one reads the idle update's old bytes; the idle `state_update` that ends such a run carries `_meta.yi.turn` (`AcpTurn`: `messageIds`, every prompt the run took in order; `end` as `RunEnd`; `kind` with `class` and `message` in the `final` line's vocabulary; the run's `usage`, everything charged to the session after the previous run's last message through this run's last, less a late settled row naming no run; a schema's `answer` or `answerError` from the checker `yi ask --schema` runs); a schema rides its own prompt's message and its run is exclusive against client text: no other prompt joins it and `_yi/steer` into it is refused, while the agent's own wakes (a child's report, mail, a heartbeat, a job or compaction note, a reminder) join it as they join any run; `_yi/stats` answers the session's statistics as `yi rpc`'s `get_session_stats` does | #2460: a client could not learn how a turn ended or what it cost, could not give one prompt a schema, and could read a session's totals only from a resume's last replay frame; an always-on record would have changed the idle frame every existing client reads | drop `turns` and `schema` from `AcpRequestYiMeta`, `crates/acp/src/turn.rs`, `crates/acp/src/daemon/turns.rs`, `AgentSession::submit_alone`, the `_yi/stats` arm and `AcpTurn`
ledger+: ACP v2 server | a session opened or resumed with `_meta.yi.turns`, or a prompt carrying `_meta.yi.schema`, gets `_meta.yi.turn` on the idle `state_update` that ends its run: every prompt it took (`messageIds`), `end`, the `final` line's `kind`, the run's `usage` and a schema's `answer` or `answerError` (`acp_protocol::a_turn_record_carries_its_own_usage_and_prompt_and_a_cancel_says_aborted`, `acp_protocol::queued_prompts_share_a_plain_run_and_never_a_schema_run`, `acp_protocol::a_schema_answer_comes_back_as_its_value_and_a_miss_as_its_error`, `acp_protocol::a_steer_into_a_schema_run_is_refused`, `acp_protocol::a_host_wake_during_a_schema_run_joins_it_and_the_answer_follows_it`, `acp_protocol::every_open_sets_the_record_opt_in_afresh_even_on_a_built_session`, T2); a client that asked for none reads the idle update's old bytes, alone or beside one that asked through the daemon, and a schema prompt's record reaches its client for that run alone (`acp_protocol::a_client_that_asks_for_no_record_sees_the_idle_update_unchanged`, `serve_daemon::only_the_client_that_asked_reads_a_shared_sessions_turn_record`, `serve_daemon::a_schema_prompt_opts_its_client_in_for_its_own_run_alone`, T2); `_yi/stats` is `yi rpc`'s `get_session_stats` (`acp_protocol::stats_over_acp_equal_what_yi_rpc_says_of_the_session`, T2)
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

A schema's instruction rides that prompt's own message, after its text, so the transcript shows
it and no other prompt or session is told it. A schema run is exclusive against client text: the
prompt never joins a running run, it waits and starts its own; no later prompt joins it; and
`_yi/steer` into it is refused with `-32602` "a schema run takes no steering". The agent's own
wakes join it as they join any run and as they do under `yi ask --schema` — a child's report,
mail, a heartbeat, a job or compaction note, a reminder — so a run that started background work
reads its report and its answer is the reply written after it. A run without a schema still
takes in the prompts queued behind it, and its record names all of them.

`usage` is everything charged to the session after the previous run's last message through this
run's last message (a session's first run counts from the session's start), so a title, a
compaction, a rewrite or a background child's late report between two runs is in the next run's
record and a run queued behind it is never counted. The one exception: a cut turn's settled cost
lands seconds after its run on a row that names no run (`settled`); no record counts it,
`_yi/stats` does, so once a run ends with nothing charged since, the session's records plus
its settled rows equal its statistics. Nothing
waits for late charges; `yi ask` still waits for them before it prints. A record is computed only
when some client wants it.

`_yi/stats {sessionId}` answers the session's `SessionStats`. A client that sends none of these
fields gets the bytes it got before.

Limits. A session's own system text (`_meta.yi.system`) is left for a follow-up: no durable
record of a session's system text exists — `yi ask --system` is not kept either — so text given
to one worker would be silently lost on a resume in another, or could change after the first
request once the worker had unloaded the session. A schema prompt queued behind a run that is
then cancelled waits, as a plain queued prompt does on main, until a later prompt starts a run,
and runs after it.
