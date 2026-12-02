---
version: 0.1231.0
decisions: D672
issue: Closes #2545
shares: #2547 both add tests to crates/cli/tests/acp_host.rs, each a new function of its own; whichever lands later merges main
shares: #2542 both change docs/sdk.md: that pull request rewrites its Install section, this one the Answer paragraph and the not-built table; whichever lands later merges main
shares: #2550 both change docs/sdk.md in different sections; whichever lands later merges main
shares: #2549 the launch-wall work waiting on #2552 also edits the SDK's core, its tests, docs and skill, in other places; #2549 merges main before it lands
raise: crate acp +12, crate types +5, tests +90, comments +1
decision: A turn's record (`AcpTurn`, `_meta.yi.turn`) gains `leftovers`, additive and absent when empty: the session's children still `running` as the run ends, as `HostSubagent` rows taken from the very `rlm.list_subagents` reply a client would read at that instant, uncapped like that reply; yi-sdk reads it as `Answer.leftovers` | the owner said "finish the sdk work", and the design's `Answer` names `leftovers: Leftovers # children and services still running`; the roster already held the rows, so the record reuses its source and its shape rather than a second notion of a live child | drop the field from `AcpTurn` (old records decode either way) and `Answer.leftovers`
ledger~: ACP v2 server | the run's `usage` and a schema's `answer` or `answerError` | the run's `usage`, a schema's `answer` or `answerError`, and `leftovers`, the children still running as `rlm.list_subagents` lists them at that instant (`acp_host::a_turn_record_lists_what_it_left_running_as_the_roster_does`, T2)
ledger+: yi-sdk Python package | `Answer.leftovers` holds the children and services still running when the turn's run ended, the same rows `list_subagents()` gives at that instant, empty when none is (`live_sdk.Children.test_a_turns_leftovers_are_the_children_it_left_running_as_list_subagents_says`, T2)
---
A program now learns at each turn's end which children and services of its session are still running: `Answer.leftovers`, a tuple of the rows `list_subagents()` returns, so it can wait for, read or stop each one. The turn record `yi acp` sends a client that asked for one carries them as `leftovers`, read from the same roster `rlm.list_subagents` answers from, at the instant the run ends; a record with none leaves the field out, and an older record decodes unchanged. A kernel cell gets no turn record and reads the family with `list_subagents()` or `status()`.

With this, every item of #2545 is built or recorded as `NotYet` with its reason: `scope=` and a private session by name are built (#2553), and `Answer.leftovers` here; `deny_write=`, `deny_read=` and `deny_url=` wait on #2552; `allow=` has no `yi ask` flag either (rules come from config); `check=` is `yi ask`'s own loop around one prompt, which an ACP turn lacks; `tokens=`, `isolation=` and `name=` neither command takes for a root; `events()` from a cursor has no stored event stream to replay; and `queue` has no ACP method for the runtime's follow-up.
