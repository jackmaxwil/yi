---
version: 0.1450.0
issue: Refs #2927
raise: crate cli +33, tests +49, comments +3
shares: #2934 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2934 leaves that row alone
shares: #2931 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2931 leaves that row alone
shares: #2926 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2926 leaves that row alone
shares: #2869 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2869 leaves that row alone
shares: #2868 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2868 leaves that row alone
shares: #2866 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2866 leaves that row alone
shares: #2865 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2865 leaves that row alone
shares: #2861 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2861 leaves that row alone
shares: #2823 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2823 leaves that row alone
shares: #2822 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2822 leaves that row alone
shares: #2817 both edit docs/YI_DESIGN.md: this branch changes only the rustix row of the dependency table, #2817 leaves that row alone
shares: #2929 both edit the rustix row of the dependency table in docs/YI_DESIGN.md: this branch adds the open-file raise; whichever lands second merges main and keeps both additions
---
A long-lived daemon worker stops failing `bash` with `Too many open files`. macOS gives a process a soft limit of 256 open files, and each loaded Python kernel holds several, so a few dozen kernels used it up. `yi` now raises its soft limit at start, to the hard limit or 10,240, whichever is lower; its children inherit it.

A Python cell that raised is now checkpointed like one that passed. It already counted as unsaved, so the worker kept its session and kernel loaded until a later cell passed.

Sessions whose snapshot has to leave a variable out still stay loaded; bounding them would drop live variables and needs a decision (#2927).
