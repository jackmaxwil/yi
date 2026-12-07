---
version: 0.1300.0
issue: Closes #2669
shares: #2635 both edit scripts/pr_autofix.py: this branch adds one chmod in credential_cases, #2635 edits other functions; whichever lands second merges main
shares: #2641 both edit scripts/pr_autofix.py: this branch adds one chmod in credential_cases, #2641 edits other functions; whichever lands second merges main
---

The fixer's selfcheck makes its credential probes' dump directory writable by the user a root job drops pull request code to, so the selfcheck passes in the forge's root guardrails job again and main and every open pull request stop reading red. The fixer's worker also copies the job's yi home only when one exists, so the box gate, whose job has none, stops failing every pull request.
