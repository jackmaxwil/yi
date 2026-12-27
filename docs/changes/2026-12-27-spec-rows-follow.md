---
version: 0.1624.0
decisions: D949
issue: Refs #2616
decision: a metric row of a checked spec keeps its number, the `spec` record says in `note` how many lines of the check name no request, the resting line is one line, its beads are the rows its count counts, and a folded step on Desktop keeps a TODO table made during it | a review of the spec and TODO tables found each of these lost or out of step | revert this change; `note` is additive and can stay
raise: tests +49
raise: crate runtime +10
raise: crate tui +5
raise: crate types +3
cut: none crates/tui/src/specrow.rs
---

**What the spec tables had dropped is back.** A check that named a metric's id hid the measured
number behind the check's words, and the terminal listed a metric row as its id alone. The row now
shows its number. The count of check lines that name no request is shown under the result in the
terminal. The line above the Plan panel is cut to one line instead of wrapping the whole request,
and draws a bead only for a row that can pass. On Desktop and the phone a TODO table made after a
step's first call no longer goes away when the step folds.
