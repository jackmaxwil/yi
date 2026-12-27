---
version: 0.1595.0
decisions: D931
issue: Closes #3200
decision: in the Collapsed view a run still going leaves a line for each of its three newest batches of tool calls in the chat, the older ones counted, and its finished line says what was done, "Worked 31 s · read 4 files, changed 1", where the orb alone said the step in hand and the line said "6 steps" | the owner, 2026-12-23: "its kind of jarring that it collapses to nothing and there are no lines for tools calls or batches of tool calls. I think we need to show something", then "Build B" to four looks replayed side by side; it amends D928. A line is worded from the calls, not the thought: in 366 recent chats a thought's first line is a median 214 characters long | have `Run::land` draw no line while the run is live, and give the orb the call's words back
shares: #3141 its draft of 2026-12-21 also edits the chat's pane and message files; each change here is a few lines in them
shares: #3193 this branch is stacked on it
shares: #3197 this branch is stacked on it
shares: #3199 it also adds its own lines to the desktop architecture page and the scene list; no line is shared
ledger+: desktop app | in the Collapsed view a run still going is a line a batch of tool calls, the newest three, with the thought gliding shut into the line of what it led to, and a finished run says what it did (`chat::pane::tests::work::a_run_still_going_is_a_line_a_batch_and_the_older_ones_are_counted`, T0)
cut: none desktop/crates/panes/src/chat/orb.rs
cut: none desktop/crates/panes/src/chat/pane.rs
cut: none desktop/crates/panes/src/chat/work.rs
cut: none desktop/crates/panes/src/chat/pane/tests/work.rs
cut: none desktop/crates/panes/src/chat/messages.rs
---
On a phone, and on a Mac set to Collapsed, Yi's work leaves lines in the chat as it goes: "Read limits.rs, keys.rs, upload.rs", "Changed limits.rs +24 −6", "Running cargo test…". The newest three stay and older ones become "3 earlier steps". The reasoning is written under them and folds smoothly into the line of what it led to, where it vanished in one frame and left nothing.

A shell command that only prints a file or searches says so, "Read bridge.py" or "Searched “take_token”", and one that begins by changing folder is named by what it ran there.

A press on a line opens that batch's steps with the reasoning behind each, and a press on the count opens them all. What was open stays open when Yi answers.

The finished line says what was done, "Worked 14 s · read 4 files, changed 1, ran 1 command", where it counted steps. The words beside the orb are now only "Thinking…" or "Working…" and the time, so nothing is said twice, and a press there no longer opens anything.
