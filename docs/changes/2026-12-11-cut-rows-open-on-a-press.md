---
version: 0.1466.0
issue: none
raise: crate console +71
raise: crate tui +57
raise: comments +10
raise: tests +166
ledger+: TUI | a press on a tool card or a folded thought opens it where it stands and a second press folds it, and the row under the pointer carries the selection ground while its cell can open
ledger+: console notebook pane | a press on a cut row shows every row, as `v` does, and the cut row lights under the pointer
cut: none crates/console/src/render.rs
cut: none crates/tui/src/render.rs
cut: desktop/crates/panes/src/ipython/pane/cell.rs | .color(colour(faint)) | the cap notice takes the tokens, so its ink and its hover ground come from one place
shares: #2907 this branch's press arm sits in the mouse event handler; the offer-into-composer work is key and composer state, so the two hunks do not meet
shares: #2867 this branch adds one hover attribute to the step row's builder; the iPad floor work changes how the grid seats that row
shares: #2862 same file and same line as #2867: the narrow-view layout, not the step row's hover
---

# A cut result opens on a press, and lights under the pointer

A result the transcript cut says so in a `[…]` or `…` row, and until now that row told the
reader what was missing without giving them a way to ask for it: the console opened a tool
card or a folded thought on a press, the TUI opened nothing at a press, and the notebook's cut
rows answered only `v`. The owner asked for a press on any result in the TUI and the desktop,
and for every cut row to carry a hover state that says it is a target.

The console and the TUI share the chat's paint, so the two surfaces move together:

- `App::hover_at` keeps where the pointer last stood, and `App::open_row_at` names the drawn
  row and cell under it when that cell can open. A press on any row of a tool card or a folded
  thought opens it where it stands, as the console already did, and a second press folds it.
- The row under the pointer is painted with the selection ground across the full pane width,
  so a cut row says it is clickable before anything is pressed. A row whose cell cannot open
  lights nothing.
- A press on a notebook's cut row shows every row, which is what `v` does and what the row
  already names; the console records every cut row it draws in the last paint's hit table, so
  the hover and the press resolve against what was on screen.

In the desktop the same rule uses Rune's existing hover ground: a chat step row already opened
on a press, and a notebook cap notice already copied its whole on a press, and both now light
under the pointer.
