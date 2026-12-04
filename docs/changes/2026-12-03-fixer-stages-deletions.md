---
issue: Refs #2546
cut: none scripts/pr_autofix.py
cut: none scripts/pr_review.py
cut: none scripts/pr_queue.py
cut: none scripts/forge_pr.py
cut: none scripts/queue_program.py
cut: none scripts/queue_shadow.py
cut: none scripts/review_program.py
cut: none scripts/guardrails/check_guardrails.sh
shares: #2626 it edits pr_autofix.py elsewhere; this changes how a fix stages and how a worker's failed build reads
shares: #2607 it edits pr_autofix.py elsewhere; this changes how a fix stages and how a worker's failed build reads
shares: #2603 it edits pr_autofix.py elsewhere; this changes how a fix stages and how a worker's failed build reads
shares: #2600 it edits pr_autofix.py elsewhere; this changes how a fix stages and how a worker's failed build reads
shares: #2599 it edits pr_autofix.py elsewhere; this changes how a fix stages and how a worker's failed build reads
shares: #2594 it edits pr_autofix.py elsewhere; this changes how a fix stages and how a worker's failed build reads
shares: #2363 it edits check_guardrails.sh elsewhere; this runs the bots' selfcheck lines with the forge's switches on
shares: #2635 it adds the fixer's tape rows; this lands first and that one merges main after
shares: #2636 it changes the environment the fixer hands its processes; the two touch different functions
---
This change fixes three faults in the fixer.

The bots' selfchecks no longer read the switches their job sets. `FIXER_STOPS=shadow`, set on the forge, reached the fixer's commit hook, whose selfcheck then failed. That refused every fix for a day. Every bot's selfcheck now starts with each such switch removed. The guardrails run them with every switch the forge can set turned on, so the shadow switches set today are proven harmless to the hook.

A fix can now record a deletion. #2596's modify/delete conflict, resolved by keeping the branch's deletion, failed when the fixer staged it, because `git add` refuses a path that is gone. A removed path is now staged as a removal.

A worker that cannot build yi now says what cargo said: its last lines, with the cut named and anything token-shaped scrubbed. The pull request is handed to a person, as the runner's fault rather than its own, and the reason also goes in the job log.
