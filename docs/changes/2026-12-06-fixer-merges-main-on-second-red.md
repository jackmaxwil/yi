---
version: 0.1316.0
decisions: D805
issue: Closes #2694
cut: none scripts/pr_autofix.py
decision: A head whose red lanes pass in the fixer's clone, whose one rerun failed again, and which is behind main with a clean merge gets main merged in once per PR per twelve hours, its row first, before the fixer hands it to a person | #2680's guardrails failed on a selfcheck main had fixed, the rerun ran the same old head, and a person was asked | drop the `merge` rerun branch in `attempt`
---

When a pull request's red gate lanes pass in the fixer's own clone and the one rerun of its head fails again, the fixer now merges main into the branch, if the head is behind main and the merge is clean, so the gate runs on a head that carries main's fixes. It does this at most once per pull request in twelve hours; after that, or when the merge cannot land, the pull request goes to a person as before.
