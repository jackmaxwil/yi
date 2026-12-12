---
issue: Closes #2919
cut: crates/console/src/render.rs | format!("❯ {} · {child}", label_of(sessions, session, width)), | a tab names the task a person pressed, never a session label and an id
cut: crates/console/src/app/chat.rs | self.fan_out(id, || { | the child branch's fan-out and pick handle moved to app/child_pane.rs, where the routing lives
cut: crates/console/src/app/mouse.rs | return; | the press dispatcher's tail arms moved into press_more to stay under the function ceiling
cut: crates/tui/src/render.rs | clear_screen(terminal); | the screen clear moved to the terminal module
cut: crates/tui/tests/child_rows.rs | ended + 1 - landed, | the table keeps landed children now, so the old count is gone
cut: crates/tui/tests/tui_e2e.rs | "a box landing below a scrolled view moves nothing" | an ended child keeps its row, so the view moves by the row it adds
cut: desktop/crates/panes/src/chat/messages.rs | use std::hash::{Hash, Hasher}; | the pane's rows cache on the transcript freshness fact instead of a hash
raise: comments +22, crate console +387, crate tui +220, tests +196
decision: a finished subagent keeps its table row after its card lands in scrollback | the owner asked to click finished and errored subagents, and a row that leaves the table cannot be clicked | restore the committed_tasks filter in roster()
---

A subagent's row in the agents table answers the mouse now, in the terminal app that `yi tui`
launches: hover tints the name and turns the pointer into a hand, and a press opens that
subagent's transcript in a pane beside its parent's chat, titled with the task's name. A second
press brings the same pane forward instead of making another.

The pane is a pane of its own kind, `PaneContent::Child`. A session's events are copied to every
pane bound to that session, so a filter on a pane's own port could never see them; the routing
sits where events are delivered, and the parent-only updates skip a child's pane. Rows are
measured as they are painted, so each row carries its own rectangle, and a subagent keeps its row
after its card lands in scrollback, so a finished or errored subagent stays there to be clicked.
That last part revises a settled rule, and it is the decision line above: until now a landed
child left the table, and tests pinned it.

The Desktop's three fixes ride along: a freshness fact on a transcript, no second replay for a
subagent the app already holds whole, and a cached message list per pane.

Still owed, in the plan under `docs/plans/`: the bounded first paint with its row cache and its
timing line, the single-view app's click, and the scroll anchor staying still when a roster row
arrives while the view is scrolled up.
