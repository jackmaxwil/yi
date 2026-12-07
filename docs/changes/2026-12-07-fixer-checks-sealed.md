---
version: 0.1327.0
issue: Closes #2711
cut: none scripts/pr_autofix.py
cut: none scripts/pr_queue.py
cut: none scripts/pr_autofix_cases.py
---
The fixer's checks no longer fail a fix for the tree's own build or spend its time on bot selfchecks it cannot change. Two selfcheck cases that drive a real fixer pass stand in for its yi build, which on a pull request's half-fixed tree failed and refused a correct fix on #2690. A fix that outran its attempt is written as its own kind, not as a gate lane, and raises the runner alarm only when a named lane outran its limit. The fixer's commit hook runs as the pull request's own gate runs, so a head that changes no script skips the bot selfchecks.
