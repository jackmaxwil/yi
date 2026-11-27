---
version: 0.1144.0
issue: Closes #2409
shares: #2404 disjoint edits to slash::compact and handle_slash routing
shares: #2400 disjoint edit moving compact in handle_slash
shares: #2396 disjoint edit moving compact in handle_slash
raise: crate acp +7, crate runtime +111, crate tui +3, tests +258
---
`/compact` now triggers compaction immediately when the session is idle instead of scheduling it for the next prompt. `yi_runtime::slash::compact` awaits `AgentSession::compact_now` (forwarding any instructions given as arguments) and reports the outcome (`compacted`, `nothing to compact`, elision, or failure), falling back to scheduling only when a turn is already running. Solo TUI routes `/compact` off the UI thread onto the tokio runtime and ACP serves `_yi/slash` for `compact` in a spawned task so `session/cancel` stays responsive while summarizing; `compact_now` emits `AgentEvent::Wait::Compaction` for the duration.
