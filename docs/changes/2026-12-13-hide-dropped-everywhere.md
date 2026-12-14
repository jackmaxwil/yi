---
version: 0.1498.0
issue: Closes #2994
ledger~: todo tool + loop coupling | ; the panel spends at most two rows on dropped steps, for five seconds after the list moved, then one count row naming `/plantree`; | ; the panel, `/plantree` and Desktop's side column draw no dropped step, and the panel's count leaves them out;
cut: crates/tui/src/planpanel.rs | format!("[…] {shown} of {total} dropped · {cap} · /plantree"), | the owner does not want to see dropped todos, so there is no dropped row left to cap or count
cut: crates/tui/src/app/planrun.rs |     pub fn drops_wake(&self) -> Duration { | no dropped row is drawn, so no five-second window wakes the frame
cut: crates/tui/src/hud.rs |     pub drops: crate::planpanel::Drops, | the panel takes no drop window
cut: crates/tui/tests/plan_panel.rs | fn a_bulk_drop_stops_at_two_rows_and_closes_on_its_own() -> TestResult { | dropped rows are never drawn, so neither their cap nor their window is tested
cut: desktop/crates/core/src/reduce/todos.rs |     pub fn live_groups(&self) -> Vec<Group<'_>> { | every caller wants the live rows now, so groups leaves dropped ones out itself
cut: none crates/tui/src/plantree.rs
cut: none desktop/crates/panes/src/chat/pane/tests/tree.rs
cut: none desktop/crates/panes/src/chat/pane/tree/plan.rs
cut: scripts/proof/tui_see/drops-close.drive | wait-frame 30000 0 of 5 dropped | the count row is gone; the drops scene shows the panel without it
---
The owner does not want to see dropped todos. #2971 hid them from Desktop's plan panel; the terminal and console panel still drew a dropped row for five seconds and then a `[…] 0 of 5 dropped · closed after 5s · /plantree` row, and Desktop's side column and `/plantree` in both the terminal and Desktop listed every dropped step. None of them draws a dropped step now: no row, no five-second flash, no count row, and a group whose steps were all dropped goes with them. The panel's count already left dropped steps out and still does. A dropped todo's child is hidden with it in `/plantree`, and the last step still in the plan closes the tree's branch. The `/plantree` title is the runtime's ledger summary line, which the model also reads, and still says how many were abandoned. A `plan` call's own row in the thread still records the drop.

The five-second window, its clock, its frame wake and the replay reset that closed it are deleted, and Desktop's `live_groups` folds into `groups`. The `drops-close` scene becomes `drops`, which plays the same five-step bulk drop and snaps the panel mid-stream and idle; the `todos` scene stops waiting on a dropped row.
