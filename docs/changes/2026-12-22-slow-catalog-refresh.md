---
version: 0.1563.0
issue: 3159
---
A model-list refresh that passes its 60 s limit no longer ends a fixer or review run. `yi_bin` in `scripts/pr_review.py` already went on with the bundled catalog when `yi catalog refresh` exited non-zero; a timeout now counts the same way and is said the same way, as exit 124. The self-check drives a refresh that never answers and fails with `TimeoutExpired` against the old code.
