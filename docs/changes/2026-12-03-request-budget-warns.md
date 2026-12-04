---
version: 0.1262.0
shares: #2363 both edit check_guardrails.sh, in different gates
---
The request budget gate is a warning on its ratchet findings: a prefix over budget, a changed tool surface or a role prefix over its baseline prints a `warn` row and no longer fails `just check` or the PR job. A broken measurement (the request_budget test failing to build or run, or printing no prefix line) still prints `FAIL` and exits 1, and `--selfcheck` still blocks.
