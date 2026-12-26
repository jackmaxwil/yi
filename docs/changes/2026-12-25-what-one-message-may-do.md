---
version: 0.1604.0
decisions: D933
issue: Closes #3231
shares: #3199 it appends a row to a finished write, and this names which calls run behind a failure
shares: #3141 it changes how a call is walled and permitted, not which calls run behind a failure
raise: tests +119, comments +6, crate loop +33, crate runtime +27, crate tools +6
cut: none crates/loop/src/batch.rs
decision: After a failed write or command a message still runs its reads and searches (`read`, `grep`, `get_context`, `session_search`, `web_search`); every other later call is answered not_run as before, and a message of more than 64 calls runs none of them (amends D581) | about 85 of 555 calls skipped after a failure were reads that could not depend on it, and five child messages held 5,077 calls that the repeat guard counted as five turns, while every other message of 37,539 held 32 or fewer | return false from `ToolAdapter::runs_after_failure`, and delete `MESSAGE_CALLS`
ledger~: pure loop + event enum | every later call answered `not_run` naming it, an interrupt still answering `aborted` | every later call but a read or a search answered `not_run` naming it, an interrupt still answering `aborted`, and a message of more than 64 calls runs none of them and says so (`loop_events::a_message_over_the_call_cap_runs_nothing_and_says_so`)
---
A read or a search behind a failed edit or command now runs, so its answer is not spent on a second request. Tests, commands, edits, todo moves and the final answer still stop, which is what D581 was for. `answer`, `ask_user`, `offer`, `show` and `annotate` count as read-kind elsewhere and are marked as resting on the calls before them, because each would speak for work that did not happen.

A message of more than 64 tool calls runs none of them. The first result says how many were sent, the cap and what to send instead; the rest are one short line each.
