---
version: 0.1334.0
issue: Closes #2742
cut: none crates/acp/src/daemon/lend.rs
cut: none docs/sdk.md
cut: none python/yi_sdk/src/yi_sdk/_core.py
cut: none python/yi_sdk/src/yi_sdk/aio.py
cut: none crates/cli/tests/acp_client_tools.rs
cut: none python/yi_sdk/tests/test_host.py
raise: crate runtime +8, tests +82
shares: #2705 it adds three names to client_tool.rs's list of Yi's own tool names; this changes the duplicate-name check and the gone-client sentence, in other hunks
shares: #2726 it adds three names to client_tool.rs's list of Yi's own tool names; this changes the duplicate-name check and the gone-client sentence, in other hunks
shares: #2728 it adds three names to client_tool.rs's list of Yi's own tool names; this changes the duplicate-name check and the gone-client sentence, in other hunks
shares: #2729 it adds three names to client_tool.rs's list of Yi's own tool names; this changes the duplicate-name check and the gone-client sentence, in other hunks
shares: #2730 it adds three names to client_tool.rs's list of Yi's own tool names; this changes the duplicate-name check and the gone-client sentence, in other hunks
---
A program's `@yi.tool` functions fail less often for reasons the model could not see or fix. A parameter typed `X | None` with no default, which the schema already marked optional, now reaches the function as `None` when the model leaves it out, instead of failing the call with Python's "missing 1 required positional argument"; a parameter with a default still gets its default. An argument the function does not declare is refused before the function runs, and the model reads which argument was unknown and which ones the tool takes. A `KeyboardInterrupt` or `SystemExit` inside a blocking tool, or the cancellation of an `async` one, now sends the model a failed result at once instead of leaving it to wait out the call's whole timeout; the interrupt, exit or cancellation then goes on as before. Two lent tools whose names differ only in case are refused when the session opens, with both names in the refusal, as names that clash with Yi's own tools already were. On `yi serve`, a lender that detaches mid-call now leaves the model the same sentence as the worker's own gone-client result, that the call got no result and may or may not have run, and a call made after the lender left says it never reached the lender and did not run. The design sketch's `kind=` permission class for `@yi.tool` and its `yi.tool.install` are left out: the tool runs inside the program, and the program's own `approve=` already decides each call. The SDK guide's tools section now states the limits, how a lent call is asked under each `approve=`, that a kernel cell cannot call one, and what a daemon session with no `approve=` does with an ask.
