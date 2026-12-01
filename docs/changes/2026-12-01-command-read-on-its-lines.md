---
issue: Refs #2515
ledger+: TUI | a shell command drawn on one row is coloured from the lines it was called with, a heredoc as the one string it is, a `$(…)` as code and a `~/path` command as one word (`toolcells::a_multi_line_command_is_coloured_from_its_own_lines`, T0)
raise: tests +49, crate tui +80, comments +3
---
A multi-line shell command is coloured correctly. A tool card shows a command on one row, and it was coloured from that row, which no longer says where a line ends: the Python inside `python3 - <<'EOF'` was read as shell, with `[` and `for` picked out as shell words, and a `#` comment greyed every command on the lines under it. The card now keeps the lines the command was called with and colours from those, so a heredoc's body is the one string it is, its closing tag ends it, and a comment ends at the end of its own line. Two readings on a single line are fixed too: what is inside `$(…)` is coloured as the code it is, even after `name=`, and a command written `~/go/bin/tool` is one bold word instead of a plain `~` and a coloured rest.
