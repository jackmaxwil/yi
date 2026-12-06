---
version: 0.1296.0
issue: Refs #2616
ledger+: desktop app | a `plan` call in the chat is drawn from the record on its result (`yi_types::plan_row`, as the terminal UI reads it): a row a change with its mark, word, step and title, the reason, question or note wrapped under it, `Not finished`, `Can't start`, `Failed` and `Needs you` in a filled chip, an answer button an option while the step still waits on the user, a run of the same refusal folded to one block, a step keeping the number it was listed with, and the whole list when the plan is made; the row above the composer is a panel with a row a group that counts the open plan, and the side column says the same count (`chat::pane::tests::plan`, the `chat/plan-*` scenes, T0)
cut: desktop/crates/panes/src/chat/plan.rs | pub fn pinned(tokens: &Tokens, key: &str, plan: &Pinned) -> El { | the one row above the composer is the panel now; it counted a place in every list the session made
cut: desktop/crates/core/src/reduce/todos.rs |     pub fn todo_count(&self) -> Option<(usize, usize)> { | it counted every list; the count is the open plan's rows, dropped ones left out
cut: desktop/crates/panes/src/chat/pane/environment.rs |         let said = format!("Todos {done} of {all} done"); | the side column says the panel's count, never a second number beside it
cut: none desktop/crates/panes/src/chat/pane/tests.rs
---
In Yi Desktop, a plan call in the chat is now a few rows that say what changed, where one grey row
showed the first line of the tool's reply.

- Each change is a row: a mark, a word (Started, Finished, Dropped, Added, Back to do), the step
  (`2 of 5`) and its title. Needs you, Not finished, Can't start and Failed sit in a filled chip in
  the agents table's colours.
- Under a row, wrapped whole: the question with an answer button an option, `You chose: …`, why a
  move was refused, why a step was dropped. A finished step says how many checks passed.
- A plan that was just made shows its goal and every step with what it comes after.
- Calls that refuse the same move on one step fold into one block with its count and first reason.
- A step keeps the number it was listed with.

Above the composer, the one-line `Plan 2 of 4` is replaced by a panel: one row for one group, else
finished groups on one line, the group in hand with a bead a step and its step, and the groups
after it. A step that asks shows its question and answer buttons there, a refused finish shows why
until the step moves, and a dropped row is listed with its reason. It counts only the open plan's
rows, and the side column says the same count.

A button sends the option's label as your reply, the same path as Send, and shows only while the
step still waits on you; an older question lists its options as text. A call with no record keeps
the one grey row, and opening any row still shows the tool's whole reply.

The standing Plan pane sketched in the proposal is not part of this change.
