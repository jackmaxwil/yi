---
version: 0.1293.0
decisions: D780
issue: Refs #2546
cut: none scripts/pr_review.py
cut: none scripts/pr_autofix.py
cut: none scripts/forge_pr.py
cut: none scripts/intake/test_bridge.py
cut: none scripts/pr_queue.py
cut: none scripts/queue_shadow.py
cut: none scripts/review_program.py
cut: none scripts/guardrails/check_scan.py
shares: #2626 it edits pr_autofix.py elsewhere; this changes the environment the fixer hands its processes
shares: #2607 it edits pr_autofix.py elsewhere; this changes the environment the fixer hands its processes
shares: #2603 it edits pr_autofix.py elsewhere; this changes the environment the fixer hands its processes
shares: #2600 it edits pr_autofix.py elsewhere; this changes the environment the fixer hands its processes
shares: #2599 it edits pr_autofix.py elsewhere; this changes the environment the fixer hands its processes
shares: #2594 it edits pr_autofix.py elsewhere; this changes the environment the fixer hands its processes
shares: #2635 it adds the fixer's tape rows to pr_autofix.py; this lands first and that one merges main after
shares: #2641 it edits pr_autofix.py and pr_queue.py elsewhere; this changes the environment the fixer and the queue hand their processes
shares: #2636 this replaces it whole on a history the secret scan reads clean; #2636 is closed once this one is open
decision: One allow-list decides what a process that runs a pull request's code may hold: build, locale and path names only, index and proxy URLs without their user:pass, and a provider key only in the one process that calls the model | the fixer's worker ran a pull request's lanes, hooks and guardrail scripts with OPENROUTER_API_KEY in their environment, and a deny-list then still passed AWS_ACCESS_KEY_ID and a proxy's password | go back to a deny-list in `pr_review.token_free`
---
A pull request's code no longer runs beside the model key. The fixer's worker used to run a pull request's gate lanes, its commit hooks and its guardrail scripts with `OPENROUTER_API_KEY` in their environment, so a test or a build script could read the key. The worker process held the key in its own environment too, where any process of the same user can read it.

Now one rule decides what each process keeps. Any process that runs a pull request's code gets only an allow-listed set of names: no provider key, cloud key, agent socket or password, an index or proxy URL without its user and password, and no tape path. Only the process that calls the model keeps the provider keys, and only the processes that push or talk to the forge keep their token.

The worker receives the keys on its standard input, not in its environment, and closes that input before it starts anything. On Linux it also stops other processes of its user from reading its memory and environment. Its copy of the job's yi home no longer carries the OAuth tokens and profiles, or a literal key in the yi config.

The fixer's own credentials are kept out of reach too. No bot job's checkout writes a token into its git config any more (the fixer's, the review's, where lenses read pull request text in worktrees of it, and the queue's, where a candidate builds), so the queue's shadow steps no longer have one to remove; a fetch or a push carries the token in that one process's environment, scoped to the forge's host. The host picks yi from main's tree before it drops to the worker's user, refreshes the model catalog there with the key and says so in the log, and the worker runs that binary or fails, never one the pull request built. Before each model turn, a root worker kills every other process of its user, so nothing a lane or hook left behind runs beside the key, and the worker puts its whole yi home back from root's copy, kernel venvs aside, so a hook cannot point the model call's key at another address through yi's config or its catalog. The model call gets only the five provider keys yi strips from its own commands. The yi path reaches the model call alone, and a URL's password is stripped from every value a pull request's code keeps.

One route stays outside this change: the commands the model runs share a user with the yi process, which holds the key; #2642 made yi undumpable on Linux, which closes it there. The selfcheck runs a model command under a stand-in yi, which is dumpable, so it proves that command reaches the provider keys and nothing else.
