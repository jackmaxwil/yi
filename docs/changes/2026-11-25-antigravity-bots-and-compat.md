---
version: 0.1392.0
issue: Closes #2407
growth: +419 adds Antigravity remote/local client version sync (oauth +207), Google 429 retryDelay/quota parsing (ai +137), and `yi catalog usage --json` (cli +75); weighed reusing raw HTTP Retry-After alone and rejected it because Google Cloud Code sends delays in JSON error details
raise: crate ai +137, crate cli +72, crate oauth +207, tests +115
cut: none scripts/pr_review.py
---

Use the Antigravity subscription as the primary provider for the review and autofix bots (defaulting
to `medium` reasoning) with automatic OpenRouter fallback when quota headroom is low or a call
fails, strip `"refresh"` from the autofix worker's token copy, parse Google Cloud Code 429
`retryDelay` / `quotaResetDelay` and `QUOTA_EXHAUSTED` responses, add `--json` to
`yi catalog usage`, and automate Antigravity client-version and header compatibility via remote
manifest/latest sync and a weekly tarball/live probe.
