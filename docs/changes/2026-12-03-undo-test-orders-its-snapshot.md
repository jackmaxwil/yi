---
version: 0.1271.0
issue: Refs #2535
raise: tests +8
cut: none crates/cli/tests/cli_surfaces.rs
---
`cli_surfaces::undo_without_a_turn_end_restores_unscoped_and_says_so` no longer fails on a busy machine. It stands in for a process that died mid-turn by deleting the session's turn-end checkpoint, and it took that checkpoint to be the file's last line. It need not be: a mutating tool call starts a per-call tree snapshot on a background thread that no tool or turn waits for, and under load that snapshot is appended after the turn end (`{"customType":"tree_snapshot",…,"call":"c0"}` as the last line). The test now finds the turn-end line and keeps only what came before it, which is also all a process that died before its turn end would have written.

The product's order is not at fault: a tree snapshot is documented as never read by `yi undo`, which pairs only `checkpoint` entries (turn start, turn end, undo), so an undo restores the same tree whichever side of the turn end the snapshot lands.
