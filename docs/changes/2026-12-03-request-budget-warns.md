---
shares: #2363 both edit check_guardrails.sh, in different gates
---
The request budget gate in check_guardrails.sh is a warning: a prefix over budget or a changed tool surface prints `warn` rows and a closing `warn check_request_budget.py exited N (warning only, not blocking)` line, and no longer fails `just check` or the PR job. Its `--selfcheck` still blocks, since it tests the gate's own comparison and not a branch's numbers.
