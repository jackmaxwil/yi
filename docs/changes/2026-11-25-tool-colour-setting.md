---
version: 0.1138.0
decisions: D626
issue: Closes #2390
decision: one setting, `theme.toolColor`, off unless set, decides every tool card at once: off, the command and the result of every tool call are one grey tone with no language colour, no colour the program printed and no path hue; on, all of them are coloured, shell output by what it holds (revises colouring every tool result, which becomes the setting's on side) | the owner: "actually i want a change: either full tool call color or grey. it should be configurable. default to grey" | reversible by starting `tool_color` true in `Theme::new`
ledger~: TUI | every tool result is coloured: | every tool card is one grey tone, command and result, unless `theme.toolColor` is on, which colours every tool result:
ledger~: TUI | while a shell command's and every other tool's output is one dim tone that drops the program's colour codes and takes no path hue | and a shell command's and every other tool's output the same way
shares: #2388 in crates/tui/src/cell.rs this changes the head's plain style and the shell grammar lookup, lines that pull request leaves alone; in docs/YI_DESIGN.md this adds to the palette paragraph near line 1382, that one changes lines 1361 and 1362; both append to docs/ledger-journeys.txt
shares: #2382 in crates/tui/tests/tui_unit.rs this changes the theme of the call-head test near line 2601, that one changes the status-row test near line 529
shares: #2389 the same paragraph of docs/YI_DESIGN.md; that pull request changes the kernel section, not this one
shares: #2387 this adds to the palette paragraph of docs/YI_DESIGN.md near line 1382; its lines are 12 and 1248
shares: #2372 the same paragraph of docs/YI_DESIGN.md, far below the subagent section that pull request adds to
shares: #2375 the same paragraph of docs/YI_DESIGN.md, far below the subagent section that pull request adds to
shares: #2377 the same paragraph of docs/YI_DESIGN.md, far below the subagent section that pull request changes
shares: #2378 the same paragraph of docs/YI_DESIGN.md, far below the subagent section that pull request changes
raise: crate console +1, crate tui +37, crate types +2, tests +97
---
Tool cards are grey unless `theme.toolColor` is on. Off, which is the default, the command and the result of every tool call are one grey tone: a read, an edit's rows, a search, shell output and a notebook cell's code and output lose their language colour, the colour codes a program printed and the hue on a file path. The rail, a failed call's red, an edit's added and removed rows and the tool's label keep their colour. On, every tool card is coloured, and shell output is typed by what it holds again, in the bright tone. The setting is the "Tool card colour" row of the console's settings pane and is read when the console or the solo chat starts; the `theme` skill teaches it.
