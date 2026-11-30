---
version: 0.1159.0
issue: Refs #2445
shares: #2363 both change scripts/guardrails/check_guardrails.sh; that pull request signs the Mac binary in the release, this one runs the forge module's selfcheck in the gate
cut: none scripts/bot_meter.py
cut: none scripts/forge_pr.py
cut: none scripts/forge_tracking.py
cut: none scripts/pr_autofix.py
cut: none scripts/pr_queue.py
cut: none scripts/pr_review.py
cut: none scripts/runner_retry.py
---
The forge bots reach the forge through one module, `scripts/forge.py`, and every call they make names its timeout. The module holds the transport (`api`, and `fgj` for the `fgj pr` and `fgj actions` verbs), which refuses to run without a timeout; `listed`, which turns an error object or any other non-list where a listing belongs into one error, `Unanswered`, in the caller's own words; and `paged`, moved from `forge_tracking.py`. Eighteen calls passed no timeout and now pass the 60 seconds their neighbours use, as do the helpers that defaulted to none (`pull`, `open_pulls`, `comments`, `timeline` and the rest), the `fgj pr create` of `just pr open` and the `fgj actions run rerun` of `just pr retry`; a merge and an update get 300 seconds, the longest limit the script gives anything. A call that did not answer is never read as an answer:

- `just pr merge` with the queue's switch unread and no `MERGE_QUEUE` in the environment says the forge did not say whether the queue is on and merges nothing; the workflows, which set the variable, use it as before. The same holds for a switch the token may not read.
- A merge or an update that did not answer says it may still land and to run `just pr status N`, never "merge refused". `just pr merge --now` takes the `queue` label off first as before and, when the merge does not answer, puts it back on a PR that had it, so a tick still lands what this did not.
- An unread login (`GET user`) is the one error, not the bot alone, so the retry cap and a round count stop instead of counting short; the sweep says so and exits 1.
- After a paid fix, a totals read that did not answer still posts the comment and its ledger row, with a footer that says the totals were not read.
- A read of the fixer's alarms that did not answer is False, which keeps a head that is red on its base waiting; it no longer ends the pass.
- A label, an alarm edit, an alarm close or a tidied body that did not answer prints one line naming the write; a close the forge refused or did not answer is not logged as closed, and a tidy whose edit did not answer posts nothing and reruns nothing. An intake import whose `autofix:hold` label did not answer is closed and refused.
- An issue read behind `just pr open`, `edit` or `check` that did not answer is the one error, not a list of false problems.

The queue's and the retry's "the forge did not list" errors, the review's comment listing and the fixer's alarm listing raise `Unanswered` with the words each printed before; the queue's still ends its tick the way it did. `forge_pr.fgj_api` is the same transport under its old name, so every selfcheck stand-in still intercepts it. Each bot's selfcheck now runs inside `forge.watched()`, which records every call into the transport or its stand-in and fails that selfcheck, naming the site, when a production call named no timeout; the forge calls no case reached (the fixer's labels and day spend, the intake's reads, the bridge's transport) are run once each under it. When the forge answers, nothing a bot posts, labels or decides changes, except that a refused alarm close and an unreadable login now say so.
