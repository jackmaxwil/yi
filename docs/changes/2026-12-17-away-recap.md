---
version: 0.1561.0
issue: Closes #3126
growth: +334 recapped the span since a session's last user message and dropped the fixed "done while you were away" notice; nothing shipped could be deleted in its place because the notice was one compiled string, and the new code is one runtime module plus an ACP route and one TUI cell family
raise: comments +4
raise: crate acp +28
raise: crate console +35
raise: crate runtime +269
raise: crate tui +10
raise: crate types +0
raise: tests +173
ledger=: console away recap | 17.4 | core | M | S | returning to a session whose ledger row is `DoneUnseen` asks the worker for a recap (`_yi/recap`), written by the summarizer over the span since the last user message and appended as a `Recap` cell in that session's own chat; no away notice is written into any other chat, and `Blocked` keeps its instant needs-your-approval note
cut: crates/console/src/app.rs | _ => "done while you were away", | the fixed away line is replaced by a recap written into the session itself
cut: crates/console/src/notify.rs | if matches!(status, SessionStatus::Blocked \| SessionStatus::DoneUnseen) { | a finished session no longer arms a note into another chat
shares: #3125 the recap adds one RequestKind and one `_yi/` handler beside theirs; conflicts are additive
shares: #3116 one constant in desktop's request list beside theirs
shares: #3069 its own drive test function beside theirs
---

A session that finished while its owner was away used to get a fixed line, "done while you were
away", appended into whichever chat held focus, once per finished turn, and the same words went
into the OS notification. It repeated and said nothing about the work.

The console now writes no away notice at all. When its owner returns to a session whose ledger
row is `DoneUnseen`, the console asks the worker for a recap (`_yi/recap`) and appends the answer
to that session's own chats, where the work it summarizes sits. The worker writes the recap on
the summarizer model over the span since the last user message (answer text, tool calls, failed
calls, bash exits), capped with the cut named in the prompt, spend booked as `side:recap` and
cleaned to one short plain line. `Blocked` keeps its instant "needs your approval" note. The
desktop asks the same route when it opens a thread with unseen work and shows the recap in that
thread's chat.
