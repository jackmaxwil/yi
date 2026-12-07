---
version: 0.1326.0
decisions: D812
issue: Closes #2511
cut: none crates/cli/tests/python_sdk.rs
raise: tests +21
decision: #2511 closes on the selfchecks, with `BOT_ASK` still unset on the forge | its last open condition was that a review round and a fix through `yi_sdk` post the same rows as through `yi ask` on the stand-in model; the fix was already compared, and the round now is; turning the switch on was never part of the issue ("nothing live changes until the owner turns it on") | reopen the issue
---

The review bot's selfcheck now runs one whole review round twice, once with the bots' model call going through `yi ask` and once through `yi_sdk` (`BOT_ASK=sdk`), on the real `yi` and the stand-in model: every lens the round itself picks for the change it reads (four for the selfcheck's change), the finding each reports and each finding's refuter, eight model calls a path. The comment the round posts must be the same on both paths, the finding, the verdict, the cost and the token counts included; only the seconds it took are left out. Until now only single model calls were compared on the two paths, and a whole fix through the fixer's worker; a whole review round was the one thing #2511 asked for that no check ran.

The forge's guardrails lane builds no `yi`, so there the selfchecks skip every case that needs one and say so, these included. They now also run where a `yi` always exists: a test in the gate's test lane (`python_sdk::the_bots_model_call_and_a_review_round_read_alike_through_yi_ask_and_the_sdk`) runs `scripts/pr_review.py --sdk-cases`, the single-call comparisons and the round, on the binary cargo built, about twelve seconds. The fixer's one comparison still runs only where its confined selfcheck finds a built `yi`.

Nothing live changes: `BOT_ASK` stays unset on the forge, so both bots still call `yi ask`. The stand-in `yi` both bots' selfchecks use to swap in the stand-in model is now one function, `pr_review.faux_shim`, which the fixer's selfcheck calls instead of holding its own copy.
