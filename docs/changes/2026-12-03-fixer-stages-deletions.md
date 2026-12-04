---
version: 0.1277.0
issue: Refs #2546
cut: none scripts/pr_autofix.py
cut: none scripts/pr_review.py
cut: none scripts/pr_queue.py
cut: none scripts/forge_pr.py
cut: none scripts/queue_program.py
cut: none scripts/queue_shadow.py
cut: none scripts/review_program.py
cut: none scripts/guardrails/check_guardrails.sh
cut: none scripts/bot_meter.py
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
This change fixes the fixer's faults found behind #2596.

The bots' selfchecks no longer read the switches their job sets. `FIXER_STOPS=shadow`, set on the forge, reached the fixer's commit hook, whose selfcheck then refused every fix for a day. Every bot's selfcheck now starts with each switch the bots' jobs set removed, the round authors, review model, `YI_BIN`, `CI` and `GITHUB_ACTIONS` among them, and a selfcheck fails if a job sets a name the seal does not clear. The guardrails run the bots' selfchecks once at each documented value of every switch and once with every value misspelled.

A modify/delete conflict is decided by who deleted. A file the pull request deleted stays deleted, with no model call, so a fix never undoes a deliberate cut, and the fix's comment names each such file and says main's change to it was not carried; #2596's conflict now resolves this way and its merge passes the commit hook. A file main deleted that the pull request edits is the model's question, asked in those words. Every conflicted path is now read from git NUL-separated, so a name with a space, a non-ASCII letter or a leading dash is checked for conflict markers in the same walk that stages it.

A main whose yi does not build is the runner's fault. Each pass builds yi once before it reads any pull request; when that fails, it opens an alarm of its own with cargo's first error and last lines, touches no pull request and takes no label off, and the next pass tries again. The first pass whose build is green closes that alarm with one comment, and the runner's lane alarm closes the same way once a pass readied the lanes it names.
