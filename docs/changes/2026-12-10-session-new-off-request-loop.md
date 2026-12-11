---
issue: Refs #2201
raise: tests +76, crate cli +23, crate types +6
ledger+: custom providers | model discovery runs off the worker's request loop, so an unreachable provider does not hold up session/new or session/list
---

A new session no longer resolves a dynamic provider's model list on the worker's request loop. The reply carries cached config options when the model is already known; otherwise it carries none and the build sends `_yi/config` when the model resolves. A slow or unreachable provider therefore cannot hold up `session/new`, `session/list`, or any other request behind it.

This keeps D598's "an unavailable dynamic provider does not delay unrelated startup" true for a daemon worker. The synchronous session-build fallback is gone, so every new session is built on its attach thread.
