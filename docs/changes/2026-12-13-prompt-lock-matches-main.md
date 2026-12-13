---
version: 0.1480.0
cut: none scripts/guardrails/baselines/tool_surface.json
---
Main's prompt lock now matches the prompts main ships. Since #2901 reworded the identity prompt's request-scope rule, and the `bash` tool's `handoff` field and the `web_search` description changed beside it, `check_request_budget.py` on main warned that the tool surface had changed and that the system prefix, 32,730 bytes, was past its 31,982-byte budget. Every branch cut from main inherited that stale lock and its warning. The `Ratchet:` commit re-measures the three baselines with the gate's own `--update`: the request budget goes from 56,559 to 55,980 bytes (system 32,730, tools 23,250), each role's first request shrinks with it, and the lock's text for `prompt:identity`, `tool:bash` and `tool:web_search` is the text main now sends.
