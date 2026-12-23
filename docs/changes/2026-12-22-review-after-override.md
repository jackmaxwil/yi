---
version: 0.1582.0
issue: Closes #3174
cut: none scripts/pr_review.py
---
An `/override` on a duplicate now lets the review bot read the pull request. The overridden round counted as settled, so nothing read the head and the draft could never leave; a new push stopped at the same duplicate again. A different duplicate, or the same one once merged, still stops the round.
