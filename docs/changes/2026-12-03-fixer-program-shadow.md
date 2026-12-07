---
version: 0.1313.0
decisions: D798, D799
issue: Refs #2546
cut: none scripts/pr_autofix.py
cut: none scripts/forge_pr.py
cut: none scripts/queue_shadow.py
cut: none scripts/review_program.py
shares: #2595 it pins the `uses:` lines of box.yml; this adds a path to box.yml's list
shares: #2626 it edits pr_autofix.py elsewhere; this adds four tape rows the live pass writes only under FIXER_SHADOW
shares: #2607 it edits pr_autofix.py elsewhere; this adds four tape rows the live pass writes only under FIXER_SHADOW
shares: #2603 it edits pr_autofix.py elsewhere; this adds four tape rows the live pass writes only under FIXER_SHADOW
shares: #2600 it edits pr_autofix.py elsewhere; this adds four tape rows the live pass writes only under FIXER_SHADOW
shares: #2599 it edits pr_autofix.py elsewhere; this adds four tape rows the live pass writes only under FIXER_SHADOW
shares: #2594 it edits pr_autofix.py elsewhere; this adds four tape rows the live pass writes only under FIXER_SHADOW
shares: #2363 it edits check_guardrails.sh elsewhere; this adds one selfcheck line beside the review program's
decision: The fixer's program decides with the fixer's own pass code (`cmd_autofix`, `attempt` and the rules they call) run over the tape, its launch seams replaced by recorded acts, not with a second copy of that ladder | the brief asks for no copy of the fixer's tables or facts, and the order of the checks in `attempt` is itself the table; what the shadow then proves is that every act is a function of what the pass read, with no hidden input, and that the act seams carry everything the pass does | restate `attempt` as a ladder of rows in `fixer_program.py` and compare it with the live pass the same way
decision: The fixer's snapshot answers the n-th call of a kind as the live pass's n-th, not its first | a pass reads a pull request again after its own writes (a missed fix is retried a tier up in the same pass, reading the row its miss wrote), which a first answer would hide | serve the first answer, as the queue's and the review bot's shadows do
---
The fixer now runs as a program in shadow beside the live pass, the third bot after the merge queue and the review bot. Nothing changes until the forge variable `FIXER_SHADOW` is set to `on`; it ships unset, and the pass's step says so.

Under `on`, each pass is taped: its forge and git calls, each fix it hands a worker (the pull request, head, kind and every input the host hands it, never a prompt or a file), each base filter it hands a worker, the conflicted paths of each merge it made in a clone, and the word it said for each pull request. After the pass, a step with no token checks the job's head out again, whose checkout keeps no credential, and runs the program over the tape. The live pass also tapes whether main's yi built and which lanes its fixes readied, so the program decides those as the pass did. A clean merge's push is replayed through the pass's own push code, so a retried blip or a refusal sorts as it did live, and after each fix the program's reads stand where the live pass's did at its word for that pull request. Then a second step folds the result into a `Fixer program shadow` day comment on the shadow issue. Neither step can fail the job, and each runs only while 150 seconds of the job's limit are left.

The program never launches a model, a worker, a gate lane, a checkout of a pull request's code or a push, and never writes to the forge: every such seam raises inside it. A fix's outcome is the worker's and is not compared; the launch and every input it was handed are. The program reads the live pass's clock off the tape, and it models `FIXER_STOPS` under each of `off`, `shadow` and `on`. Under `FIXER_STOPS=shadow`, each compared pass also counts what `on` would have changed, as rows the day's comment keeps a running count of.

A selfcheck now runs a workflow's steps only through a runner confined to the directory its case made. The runner refuses a step that downloads, installs or names a path outside that directory before it runs, and puts stand-ins for `curl`, `wget` and `git clone` that fail loudly first on the step's PATH.
