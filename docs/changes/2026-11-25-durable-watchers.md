---
version: 0.1145.0
issue: Closes #2403
growth: +1471 built on existing JobStore/Scheduler/TodoStore/DeliveryHub primitives instead of a parallel daemon; weighed reusing exec:// channel adapters directly, but multi-condition triggers (success/fail/fail_probe/stall), transient SSH-255 retry classification, live progress mirroring, CLI/slash controls, and Python host verbs needed dedicated watcher state
cut: none crates/runtime/src/schedule/clock.rs
cut: none crates/runtime/src/todo/tool.rs
shares: #2400 adds only "watch" to the slash-command match arm in crates/tui/src/input.rs
shares: #2396 adds only "watch" to the slash-command match arm in crates/tui/src/input.rs
raise: crate cli +135, crate runtime +1226, crate tui +2, crate types +108, tests +766, comments +2
---
Yi now supports first-class durable watchers for multi-hour local and remote jobs past `bash`'s
600 s ceiling, built on the existing `JobStore`/`Scheduler`/`TodoStore` wake path (Closes #2403).
A watcher is armed via `todo` `block` (`watch: {probe, every?, success?, fail?, fail_probe?,
progress?, stall?, timeout?}`) or the dedicated Python kernel API (`yi.watch` and `rlm.watch*`
backed by `rlm_watch.{create,list,show,check,cancel}`). Probes poll with zero LLM tokens across
disconnects and laptop sleep, classify probe timeouts, SSH exit 255, and network/transport errors
as transient retries rather than false failures or stalls, mirror live progress onto the blocked
todo row (`watchProgress`), and wake the session (even if idle) with a fenced `<watcher>` payload
carrying the matched trigger (`succeeded`, `failed`, or `stalled`) and loud-cap bounded output.
Users can inspect, probe immediately, or cancel watchers via `/watch` in TUI/console/ACP and
`yi watch [list|show|check|cancel] [--json] [--session <id>]`, guided by `skills/yi/watch/SKILL.md`.

Rollback: a todo blocked on a watch stores its `on` as an object that builds before this change
cannot read; unblock or cancel watch-blocked todos before downgrading.
