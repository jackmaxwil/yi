---
version: 0.1453.0
decisions: D874
issue: Closes #2905
decision: the composer offers the next list item as a dim marker that a key takes, not as text Enter writes | Enter is the send in this box, so a marker written on every Enter makes one slip mid-list fire a half-written brief; nothing is written until the person takes it | reversible by dropping `crates/tui/src/list.rs` and the marker row, which no other path reads
growth: +262 src, a marker rule, the row it draws and the keys that take or refuse it in two codebases; the row is a pure function of one line and reuses the box's existing dim style, and the four construction sites of the Desktop composer gained one field rather than a new pane
raise: crate tui +264
raise: tests +143
raise: comments +17
cut: none crates/tui/src/composer.rs
---

A listed line in the composer offers the item after it. Write `1. gate is red`, press Enter, and a
dim `2. ` waits on the row under the caret with the caret still at the end of the line it is on. Tab,
Enter or the right arrow take it, writing the new line and the marker as one undo step. Esc,
Backspace, Delete or the left arrow refuse it, and each does its own work as it always did. Enter on
an item refuses nothing: no marker is offered on a line that holds no text, so a finished list ends
with one Enter that sends it, and the bare `3. ` the list ends on is dropped from the message rather
than shipped.

The rule is one line of the draft: `crates/tui/src/list.rs` reads a leading indent and a marker
(`-`, `*`, `+`, `1.`, `1)`, `> `, `- [ ]`), counts an ordered item's number up, and keeps the indent
so a nested item stays nested. It says nothing about a line inside a fence, where a dash is code. A
guest line is the whole offer: the marker is drawn only where the caret ends the box's last line, so
the row it draws is a row the box grew for it, and nothing has to be written to show it.

The offer is not a mode. The only lines where Enter stops sending are lines that start with a marker
and hold text, and the box already says what it is doing by drawing the marker; every other line
sends exactly as before. The marker never reaches the message, the model, or the transcript, and a
paste is untouched: only a key takes an item.

The Desktop's composer keeps the same rule in `desktop/crates/panes/src/chat/composer/list.rs`, since
its workspace reaches yi's types and browser crates only and not the terminal's box. It offers the
marker as a dim row under the box rather than inside it, because its text field is a platform edit
that draws its own lines; the keys and the rule are the same. The two rules are written twice on
purpose, and the duplication guardrail counts `crates/*/src` only.

A defect found while wiring it: the Desktop composer trimmed the draft before it read it, so the
marker's own trailing space was gone by the time anything looked for an item. It now strips the
finished list's marker before the trim.

The terminal box was at the thousand-line ceiling and could not grow, so the offer's four methods
moved to `composer/marker.rs` and the row-wrapping helpers to `composer/layout.rs`. Nothing was
deleted: `cut: none` is in this file's header because `composer.rs` loses lines on net to the two
new modules, not because a behaviour left.
