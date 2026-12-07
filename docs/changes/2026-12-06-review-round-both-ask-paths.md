---
issue: Closes #2511
decision: #2511 closes on the selfchecks, with `BOT_ASK` still unset on the forge | its last open condition was that a review round and a fix through `yi_sdk` post the same rows as through `yi ask` on the stand-in model; the fix was already compared, and the round now is; turning the switch on was never part of the issue ("nothing live changes until the owner turns it on") | reopen the issue
---

The review bot's selfcheck now runs one whole review round twice, once with the bots' model call going through `yi ask` and once through `yi_sdk` (`BOT_ASK=sdk`), on the real `yi` and the stand-in model: every lens the round itself picks for the change it reads (four for the selfcheck's change), the finding each reports and each finding's refuter, eight model calls a path. The comment the round posts must be the same on both paths, the finding, the verdict, the cost and the token counts included; only the seconds it took are left out. Until now only single model calls were compared on the two paths, and a whole fix through the fixer's worker; a whole review round was the one thing #2511 asked for that no check ran.

Nothing live changes: `BOT_ASK` stays unset on the forge, so both bots still call `yi ask`. The stand-in `yi` both bots' selfchecks use to swap in the stand-in model is now one function, `pr_review.faux_shim`, which the fixer's selfcheck calls instead of holding its own copy.
