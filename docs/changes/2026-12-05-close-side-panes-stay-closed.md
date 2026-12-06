---
raise: crate console +63, tests +45, comments +2
---

A notebook or review pane the user closes alt+x stays closed. The console remembered only the
side panes it had opened itself, so a pane opened by hand with alt+j or alt+r left no record, and
the next kernel cell or tracked edit split it back open beside the chat. Closing a side now counts
that session as one whose side has been shown, which is what the auto-open already checks, so it
never opens one behind the user again. The idle auto-close still returns on the next cell.
