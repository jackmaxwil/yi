---
version: 0.1321.0
issue: Closes #2700
cut: none scripts/pr_autofix.py
shares: #2701 that branch changes the description-section lookup; this one changes only the lane time table, far apart in the same file
---

The fixer's estimate of how long each gate lane takes is remeasured from the last three days of gate runs: guardrails 706 s, test 975 s, desktop 1299 s at the p90, up from 284, 841 and 1151. A gate fix that cannot fit its lanes twice and a model turn now waits or raises the runner alarm instead of running past its pass's end.
