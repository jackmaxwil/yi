---
version: 0.1200.0
issue: Closes #2503
cut: none .forgejo/workflows/postmerge.yml
cut: none crates/cli/tests/acp_client_tools.rs
cut: none docs/FORGE.md
cut: none scripts/guardrails/check_workflows.py
raise: tests +10
---
Two post-merge reds on main repaired. The lent-tool test now accepts the `_yi/tool_call` request and the call's in-progress `tool_call_update` in either order: the update rides the session's event forwarder and the request the tool's own thread, so nothing orders them, and the Linux runner saw the request first. The `record` job's `scripts/forge_pr.py ratchet --forge-measured` step is gone, with its `ratchet_outcome` output and the push job's final check of it: the option left with the dist size gate, so the step failed on every run and turned the push job red after the recording had landed. check_workflows.py no longer requires that step, and docs/FORGE.md no longer describes it.
