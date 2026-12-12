---
cut: crates/console/src/render.rs | format!("❯ {} · {child}", label_of(sessions, session, width)), | a tab names the task a person pressed, never a session label and an id
raise: comments +22, crate console +387, crate tui +220, tests +196
decision: a finished subagent keeps its table row after its card lands in scrollback | the owner asked to click finished and errored subagents, and a row that leaves the table cannot be clicked | restore the committed_tasks filter in roster()
---

A press in the agents table now opens that subagent's transcript beside its parent's, in the
terminal app that `yi tui` launches. This is the pane and the key path of the plan in
`docs/plans/2026-12-11-subagent-transcript-panes.md`: the mouse click, the bounded first paint
with its row cache, the single-view app and the Desktop's three fixes are later work.

A subagent's pane is a pane of its own kind, `PaneContent::Child`, not a session pane with a
field. A session's events are copied to every pane bound to that session, so a filter on a
pane's own port could never see them; the routing sits in `fan_out` and in the reduction
instead, and the parent-only updates (goal, plan, todos, claims, configuration) skip a child's
pane. One `Command::ChildHistory` goes out when the pane is made, and a repeated reply is
routed to that pane only.

The pane's title is the subagent's task name, taken from the parent's own roster before the
split, so the tab reads like the row that was pressed. `App::open_picked_child` is the one new
key seam in the solo app: Enter on a picked row binds the draft when that subagent asks a
question, as before, and otherwise returns the id for the host to open, so pressing a row no
longer swaps the parent's transcript into that subagent's branch.

No issue is filed yet, so no pull request can open against this branch and the feature ledger's
row is owed at that point. Nothing here is committed.
