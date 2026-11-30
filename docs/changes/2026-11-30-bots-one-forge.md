---
issue: Refs #2445
cut: none scripts/forge_pr.py
cut: none scripts/forge_tracking.py
cut: none scripts/pr_autofix.py
cut: none scripts/pr_queue.py
cut: none scripts/pr_review.py
cut: none scripts/runner_retry.py
---
The forge bots reach the forge through one module, `scripts/forge.py`, and every call they make names its timeout. The module holds the transport (`api`, and `fgj` for the `fgj pr` and `fgj actions` verbs), which refuses to run without a timeout; `answered`, which turns a call that did not answer into the error object a caller already reads as a refusal; `listed`, which turns an error object or any other non-list where a listing belongs into one error, `Unanswered`, in the caller's own words; and `paged`, moved from `forge_tracking.py`. Eighteen calls passed no timeout and now pass the 60 seconds their neighbours use, as do the helpers that defaulted to none (`pull`, `open_pulls`, `comments`, `timeline` and the rest), the `fgj pr create` of `just pr open` and the `fgj actions run rerun` of `just pr retry`. Where a newly bounded call's answer was already read as a refusal (a merge, an edit, a label, the queue's switch), a call that does not answer reads the same way, saying `no answer within 60 s`; `just pr open` says the forge did not answer. The queue's and the retry's "the forge did not list" errors, the review's comment listing and the fixer's alarm listing raise that one error with the words each printed before; the queue's still ends its tick the way it did. `forge_pr.fgj_api` is the same transport under its old name, so every selfcheck stand-in still intercepts it, and the module's own selfcheck reruns every bot selfcheck with each call's timeout recorded and a forge stand-in that refuses: a call with no timeout, or a stand-in a selfcheck no longer reaches, fails it. When the forge answers, nothing a bot posts, labels or decides changes; when it hangs, the call now ends at its limit instead of at the job's.
