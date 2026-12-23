---
version: 0.1591.0
decisions: D928
issue: Closes #3190
decision: the apps draw a run of tool calls and thoughts as one line, "Worked 31 s · 6 steps", in a new Collapsed view that a phone starts on; a Mac starts on Compact as before, and the view is one setting for every chat of an app, not one a chat | the owner, 2026-12-23: "Lets do C as default with B as optional setting -- the Yi TUI already has verbose, compact, collapsed settings we can follow that code path", after "takes up way too much space and is low value to user"; in 126 recent chats (15,214 calls) 83% of steps sit in unbroken runs of three or more, and six took 620 of a phone's 750 points. It amends D715 for this view alone: a plan's step in hand no longer stays open in the transcript, the plan's own line over the composer says it | give `View::first` in the phone's root `View::Compact`, or delete `chat/work.rs` and the `Collapsed` arm
shares: #3141 its draft of 2026-12-21 also edits the chat's pane, composer and view files and three test files; each change here is a few lines in them
cut: none desktop/crates/app/src/shell/view/tests/phone.rs
cut: none desktop/crates/app/src/shell/view/tests/plus.rs
cut: none desktop/crates/panes/src/chat/orb.rs
cut: none desktop/crates/panes/src/chat/composer.rs
cut: none desktop/crates/panes/src/chat/messages.rs
cut: none desktop/crates/panes/src/chat/pane.rs
cut: none desktop/crates/panes/src/chat/tools.rs
---
On a phone, what Yi does between two things it says is one line: "Worked 31 s · 6 steps", with "1 failed" in red when a step failed. A press opens it to a row a step, and a press on a row opens that step's code and output. While Yi is still at it the line is beside the orb instead, saying what the step in hand is for over "6 steps · 23 s", and a press there opens the steps so far. Questions, approvals, pictures, subagents and files Yi shows you are never folded away.

Settings has "Steps" under Chat, the same choice as View in the message box's plus menu: Collapsed, Compact, Reasoning or Verbose. It is now kept across restarts and holds for every chat. A phone starts on Collapsed and a Mac on Compact.

A phone's Compact view is one row a step, named by the thought that led to it, where it was a thought line, a code line and a link. On both apps "Open in IPython" is inside the opened step only, and a step's line shows the first line of code that does something, not an import or a comment. A wait that is over keeps its time bar inside its step as well.

Folding a long run, or changing the view over one, takes a quarter of a second; it glided at the pace of streamed text, two hundred steps in over three seconds with the pane empty under them. A message being read stays where it is.
