---
issue: Closes #2460
growth: +318 the turn record (`AcpTurn`) and three request fields in yi-types (+53), the run-end fold and the schema answer loop moved out of `yi ask` into yi-runtime so the worker reads a run by the same rule (+174 in runtime against 113 cli lines gone), and in crates/acp the per-session system text, the prompt schema, the record built on the idle update and `_yi/stats` (+206). Weighed and left out: a second copy of the `final` kind rule in the worker, refused by the duplication gate, and keeping the record on every idle update, which would change the frame every existing client reads
raise: crate acp +206, crate runtime +174, crate types +53, tests +432, comments +16
cut: none crates/cli/src/ask.rs
shares: #2442 both change crates/cli/src/main.rs; that pull request runs kernel recipes, this stack shares one JSON line printer there
decision: an ACP client asks for a run's end record by opening or resuming a session with `_meta.yi.turns: true`, or by prompting with `_meta.yi.schema`; the idle `state_update` that ends such a run carries `_meta.yi.turn` (`AcpTurn`: the newest prompt's `messageId`, `end` as `RunEnd`, `kind` with `class` and `message` in the `final` line's vocabulary, the run's own `usage` by the `mark`/`usage_since` rule after the settled charges drain, and a schema's `answer` or `answerError` from the checker `yi ask --schema` runs); `session/new` and `session/resume` take the session's own system text under `_meta.yi.system`; `_yi/stats` answers the session's statistics as `yi rpc`'s `get_session_stats` does; a client that sends none of these fields gets the frames it got before | #2460: a client could not learn how a turn ended or what it cost, could not give one session its own system text or one prompt a schema, and could read a session's totals only from a resume's last replay frame; an always-on record would have changed the idle frame every existing client reads | drop `turns`, `system` and `schema` from `AcpRequestYiMeta`, `crates/acp/src/turn.rs`, the `_yi/stats` arm and `AcpTurn`
ledger+: ACP v2 server | a session opened or resumed with `_meta.yi.turns`, or a prompt carrying `_meta.yi.schema`, gets `_meta.yi.turn` on the idle `state_update` that ends its run: the prompt's `messageId`, `end`, the `final` line's `kind`, the run's own `usage` and a schema's `answer` or `answerError` (`acp_protocol::a_turn_record_carries_its_own_usage_and_prompt_and_a_cancel_says_aborted`, `acp_protocol::a_resumed_sessions_turn_reports_only_its_own_usage`, `acp_protocol::a_schema_answer_comes_back_as_its_value_and_a_miss_as_its_error`, T2); a client asking for none sees the idle update unchanged (`acp_protocol::a_client_that_asks_for_no_record_sees_the_idle_update_unchanged`, T2); `_meta.yi.system` gives one session its own system text, through the worker and the daemon (`acp_protocol::a_sessions_system_text_reaches_it_and_no_other_session`, `serve_daemon::the_daemon_carries_a_sessions_system_text_and_turn_record_to_that_session_alone`, T2); `_yi/stats` is `yi rpc`'s `get_session_stats` (`acp_protocol::stats_over_acp_equal_what_yi_rpc_says_of_the_session`, T2)
---
An ACP client can learn how a run ended and what it cost, give a session its own system text,
ask one prompt for a typed answer, and read a session's totals (Closes #2460; with #2458 and
the methods change it completes #2452's turn-end record).

A session opened or resumed with `_meta.yi.turns: true`, and any prompt that carries
`_meta.yi.schema`, gets a record under `_meta.yi.turn` on the idle `state_update` that ends the
run: the newest prompt's `messageId`, `end` (`stop`, `aborted` for a cancelled run, `error`, …),
the `final` line's `kind` with its `class` and `message`, the run's own `usage` summed from its
first prompt after the settled charges drain, and, for a schema, the matching `answer` or the
checker's `answerError`. `yi ask` and the worker now share the rule that reads a run's end
(`yi_runtime::run_close`) and the schema checker (`yi_runtime::schema::answer`).
`_meta.yi.system` on `session/new` or `session/resume` takes the slot `--system` fills, for that
session only; the daemon forwards it untouched. `_yi/stats {sessionId}` answers the session's
`SessionStats`. A client that sends none of these fields gets the bytes it got before.

The text and the `turns` flag live in the worker that heard them: a resume in another worker, a
worker the daemon replaces, or a daemon restart runs without them until the client's resume
sends them again (`acp_protocol::a_resume_in_another_worker_without_the_fields_has_no_system_text_or_record`).
