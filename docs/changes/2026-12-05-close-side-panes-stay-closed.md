---
version: 0.1352.0
shares: #2665 both edit crates/console/src/app/editor.rs on different lines: this branch adds one call in close_tab_or_pane, #2665 reworks the editor's parse checkpoints in its draw path; whichever lands second merges main
raise: crate console +56, tests +45, comments +2
---

A notebook or review pane the user closes alt+x stays closed. The console remembered only the
side panes it had opened itself, so a pane opened by hand with alt+j or alt+r left no record, and
the next kernel cell or tracked edit split it back open beside the chat. Closing a side now counts
that session as one whose side has been shown, which is what the auto-open already checks, so it
never opens one behind the user again. The idle auto-close still returns on the next cell.
