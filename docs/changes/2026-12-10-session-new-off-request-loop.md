---
version: 0.1458.0
issue: Refs #2948
raise: tests +98, crate cli +16, crate types +6
ledger+: custom providers | model discovery runs off the worker's request loop, so an unreachable provider does not hold up session/new or session/list
cut: crates/acp/src/launch.rs | let Some(defaults) = (self.defaults)() else { | the synchronous session build that ran a dynamic provider's discovery on the request loop; every session now builds on its attach thread
cut: crates/acp/src/lib.rs | fn attach(&mut self, store: &SharedSession) -> Result<String, String> { | the synchronous attach the request loop called; its only caller was the removed fallback
---

A new session no longer resolves a dynamic provider's model list on the worker's request loop. The reply carries cached config options when the model is already known; otherwise it carries none and the build sends `_yi/config` when the model resolves. A slow or unreachable provider therefore cannot hold up `session/new`, `session/list`, or any other request behind it.

This keeps D598's "an unavailable dynamic provider does not delay unrelated startup" true for a daemon worker. The synchronous session-build fallback is gone, so every new session is built on its attach thread.
