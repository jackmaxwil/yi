---
version: 0.1295.0
issue: Closes #2578
ledger+: desktop app | the chat draws the children a call spawned as a table under that call, read through `yi_types::agent_row` as the terminal UI reads them (one child a plain row; two or more a headline with a filled chip for each of Asks you, Failed and Stuck, a header row, column lines, a row a child in need order then spawn order; past eight the calm ones as dots with an exact `N more`), an asking row holds its whole question and an answer field that sends to that child, a press on a row or a dot opens the child's chat, Stop shows over a running row under the pointer, children with no recorded call get a table at the end of the open turn, and the side column's Background lists counts by state (`chat::pane::tests::agents::an_asking_row_shows_its_whole_question_and_answer_sends_to_that_child`, T0)
cut: none desktop/crates/panes/src/chat/pane/environment.rs
cut: none desktop/crates/panes/src/chat/pane/child.rs
cut: none desktop/crates/app/src/shell/view/tests/environment.rs
raise: crate tui +650, crate types +179, tests +2073, comments +43
---
In Yi Desktop's chat, the children a call spawned are now a table under that call, where one link, "Open X's chat", stood.

- One child is a plain row: its mark, its name in sentence case, a state word when it is not simply working, what it is doing now, and how long it has run.
- Two or more are a table with a header row (Name, State, Now, Time; the fourth reads Result once every child has ended), column lines and a row a child, the ones that need you first. A line above gives the count, a filled chip for each of Asks you, Failed and Stuck that is not zero, then `Working N · Done N` and the family's clock.
- Past eight children the ones that need you and the first working ones keep rows; the rest are dots in one wide cell, in tens, with an exact count.
- A row that asks shows its whole question, wrapped, and an answer field with an Answer button under it: the answer goes to that child without opening it. One asking row holds the live field; a press on another asking row's box moves it there, empty.
- A press on a row or a dot opens that child's chat. Stop shows in place of the time while the pointer is over a running row.
- Children whose record names no call are drawn as one such table at the end of the open turn, so no child is invisible.
- The side column's Background section lists counts by state (`Asks you 1`, `Working 3`, `Done 1`) where it listed the running children by name; a press opens the Agents pane.

The rows are read through `yi_types::agent_row`, the reading the terminal UI uses, so the two draw the same order, words and marks.
