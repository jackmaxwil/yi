---
version: 0.1617.0
decisions: D944
issue: Refs #2616
decision: the spec is drawn as a table of requests from a typed record on the `spec` result (`yi_types::spec_row::SpecCall` under `details.spec`), and Desktop and the phone draw the TODO list as its twin; each table stands where it was made and later calls change it there, a line each rests over the reply box while something is open, and the side column says only the mark and the count; titles are one word, `Spec` and `TODO` | the owner chose it from rendered options, "Build A", after refusing a round whose titles were sentences ("should be an icon or one word"); a spec was the tool's own text in every app, and Desktop listed the todos three times | revert this change: the `spec` call is a generic row again and `plan/panel.rs` draws the panel over the composer; the record on the tool result is additive and can stay
ledger~: spec (harness-run requirements check) | the `spec` tool's `freeze` | a `spec` result carries `details.spec`, a row a requirement with what its check looks at, and the terminal draws the made spec as a table, a later check as its count with the passing ids on one line and each missing request whole, and a line above the Plan panel while a request is open (`spec_rows::a_later_check_prints_only_what_it_found`, T0); the `spec` tool's `freeze`
growth: +499 the typed spec record (types), the rows the `spec` tool fills in (runtime) and the terminal table that draws them; weighed for deletion: the generic text row `spec` had stays for old sessions with no record, and the terminal reuses the Plan rows' own grid instead of a second one
raise: tests +327
raise: comments +12
raise: crate runtime +146
raise: crate tui +237
raise: crate types +116
shares: #3141 it adds module lines in types, one field where the chat pane builds a frame, and rewrites another phone test; this adds one module line, the resting lines and one other test's fixture
shares: #3252 it adds its own module and scene names; this adds one line beside each and one paragraph on the tables
shares: #3259 it adds its own module and scene names; this adds one line beside each and one paragraph on the tables
cut: none crates/runtime/src/spec/tool.rs
cut: desktop/crates/core/src/reduce/todos.rs | pub const LIST_ROWS: usize = 24; | it capped the side column's list of todos, which is gone: the column says the count
cut: desktop/crates/panes/src/chat/pane/tests.rs | assert_eq!(side.len(), 4, "every item of the list is there: {side:?}"); | it pinned the side column's list of every todo
cut: desktop/crates/panes/src/chat/pane/tests/plan.rs | fn the_panel_asks_the_question_with_buttons_that_reply() -> Check { | the panel over the composer asked a question the chat row also asked; the table's row asks it once
cut: none desktop/crates/panes/src/chat/plan.rs
cut: none desktop/crates/panes/src/chat/plan/rows.rs
cut: desktop/crates/panes/src/chat/plan/panel.rs | pub fn folding( | the panel over the composer drew the whole list a second time; it is one line now, which a press opens to the table
cut: desktop/crates/panes/src/chat/pane/environment.rs | fn mark(state: &TodoState) -> &'static str { | the side column listed every todo a third time; it says the mark and the count
---

**The spec and the TODO list are twin tables.** A `spec` call was drawn as the tool's own text in
every app. It is now a table titled `Spec`, a row per requirement with a mark, its words and its id.
In the terminal the call that made it prints the table; a later check prints its count, the ids that
passed on one line, and each missing requirement whole. One line rests above the Plan panel while a
requirement is open. The terminal's TODO list is unchanged.

Desktop and the phone draw both tables where they were made, and every later call changes them in
place. Finished groups fold to a line, a failing row or a row with a question is the only filled one,
and a question is answered in its own row. All done, a table is one line that opens. One line each
rests over the reply box while something is open, and the side column says the mark and the count.

A step line now counts its step in the whole list; it said "5 of 10" for the seventh, because it
counted only the steps the call had moved.

A `spec` result carries the rows under `details.spec`. The field is additive: an older session has
none, and its calls keep the row they had.
