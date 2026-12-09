---
version: 0.1322.0
decisions: D808
issue: Closes #2699
cut: none scripts/guardrails/check_guardrails.sh
shares: #2363 #2363 signs the Mac release and touches another part of check_guardrails.sh; this adds a guard before the bot selfcheck rounds
decision: A pull request that changes no script, workflow or kit skips the bot programs' selfchecks in its guardrails lane; the desktop lane caches its build under its own key, saved on main; the box job runs only on a ready head, on a push or an edit, which is how a draft is readied | the five shared runners were saturated and a queue candidate took 50 minutes: the fixer's selfcheck stretched guardrails from 4 to 10 minutes, the desktop lane built cold in 12-22 minutes, and box held 27% of the busy runners on draft pushes | drop the `BOTS` guard in check_guardrails.sh, the desktop `workspaces` key, and box.yml's draft condition
---

Pull request checks and the merge queue run faster. A pull request that changes no script, workflow or kit no longer runs the bot programs' selfchecks in its guardrails lane; main, the queue candidate and `just check` still run them. The desktop lane reuses a build cache that main keeps warm. The box job, which proves the fixer's worker, now runs when a pull request is ready rather than on every draft push.
