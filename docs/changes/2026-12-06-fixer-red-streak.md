---
version: 0.1302.0
issue: Closes #2684
shares: #2672 both edit scripts/pr_autofix.py on different lines; whichever lands second merges main
shares: #2635 both edit scripts/pr_autofix.py: this branch adds the red-streak rule beside the gate hand-off, #2635 edits other functions; whichever lands second merges main
shares: #2641 both edit scripts/pr_autofix.py: this branch adds the red-streak rule beside the gate hand-off, #2641 reworks the repair loop; whichever lands second merges main
---

The fixer no longer hands a pull request to a person when its red gate lane passes in the fixer's clone and that lane has failed on five or more heads in a row with no green run between: it holds the pull request under one alarm, with no comment or model call, and reruns it once after the lane runs green on another head.
