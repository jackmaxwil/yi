---
version: 0.1599.0
issue: Closes #3229
cut: none crates/runtime/src/plan/loop_coupling.rs
raise: tests +92, comments +8, crate runtime +57
ledger+: todo tool + loop coupling | a row blocked on the user or a child no longer ends the turn over a row that can still move, and a pending row whose `after` is unmet is not one (`todo_coupling::a_blocked_row_does_not_end_the_turn_over_one_that_can_move`)
ledger+: final answer (`answer`) | a number a tool or the user showed under an earlier prompt of the session is sourced (`todo_coupling::a_number_measured_before_continue_is_still_sourced`)
---
The stop gate judges the whole list and the whole session. A turn used to end at the first row blocked on the user, even with other rows still workable: 58 of 76 plain stops with work open, over the owner's sessions since 2026-11-30, had such a row. Both postures, the session list's and the plan's, now continue while any row can move, and only then ask, wait or go quiet. In a plan an external wait still outranks a todo the owner is running, because a todo split into a sub-plan reads as running for as long as the sub-plan is open. A pending row that depends on the blocked one is not movable, so a question that decides everything still ends the turn. The caps are unchanged.

The check for a number no tool printed forgot everything at each typed message, so "continue" made every earlier measurement unsourced: 326 of 368 flagged numbers had been printed earlier in the same session, and 61 answers dropped all of theirs. The history now keeps the digit runs of earlier prompts, not their text, and drops them with the rest on a rewind. What proves a row done still resets at each prompt.
