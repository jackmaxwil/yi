---
version: 0.1355.0
issue: Refs #2784
shares: #2727 it changes the fixer's daily cap, worker start and asker; this adds a line of step timings to the fixer's comment and touches none of those
cut: none scripts/pr_autofix.py
cut: none scripts/pr_autofix_cases.py
---
A fixer attempt that ran out of time said only that its time was spent, never where the time went: the worker's timestamped lines were kept only when it was killed, and its lane runs, its base trial and its commit printed none. The worker now marks the start of each lane run, the base trial and the commit beside its model turns and commit hook, and every attempt whose worker printed marks carries one line just above the comment's status line, such as `steps: setup 0m42s · lanes guardrails 11m46s · turn 1 (low) 8m32s · commit 0m04s`, each step timed from its mark to the next. A worker killed past its time still shows its last lines as before. The ledger row is unchanged, and no limit, verdict, label, tier or retry changes.
