---
version: 0.1303.0
issue: Closes #2670
shares: #2671 both edit scripts/pr_autofix.py on different lines; whichever lands second merges main
shares: #2635 both edit scripts/pr_autofix.py: this branch changes the commit call's timeout, #2635 edits other functions; whichever lands second merges main
shares: #2641 both edit scripts/pr_autofix.py: this branch changes the commit call's timeout, #2641 reworks the repair loop around it; whichever lands second merges main
---

The fixer's commit, which runs the pull request's commit hook and so builds the workspace, gets the fix's 1,200 s deadline instead of git's general 300 s, so a hook slowed by runner load no longer loses a paid fix.
