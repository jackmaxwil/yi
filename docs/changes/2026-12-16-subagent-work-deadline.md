---
version: 0.1574.0
decisions: D917
issue: Closes #3113
growth: +400 reuse the lease deadline, cleanup reserve and stop grace; no parallel deadline path added, and the new hard stop and extension paths were kept to one verb and one record
raise: crate acp +6, crate runtime +353, crate types +41, tests +460
decision: A child's work deadline is an inherited absolute lease clock with no fixed role default, a 60 s minimum for an inherited window, a protected final-answer reserve, a hard stop at expiry, and a parent-only rlm.extend bounded by the parent's remaining clock; the 30 s stop grace and cleanup reserve stay separate | the 30 s values in the lease read as a work deadline and a parent near its clock can silently lease a child no useful time, while a forced last word can overrun the lease | delete lease_extended, rlm.extend, the inherited minimum and the child deadline timer, and restore the old reserve formula
ledger~: kernel + ipython + rlm() subagents | children admitted under a lease, a wall and the family cap | children admitted under a lease, a wall and the family cap, with a child work deadline inherited from the parent's remaining clock (60 s minimum, 30 s cleanup reserve), a protected final-answer reserve, a hard stop at expiry and a parent-only rlm.extend within the parent's remaining clock
cut: none crates/acp/src/host.rs
cut: none crates/runtime/src/lease.rs
cut: none crates/runtime/src/session/deadline.rs
shares: #3117 docs/YI_DESIGN.md only changes the lease and deadline bullet under section 11
shares: #3088 docs/YI_DESIGN.md only changes the lease and deadline bullet under section 11
---
A child's lease deadline is a work budget, not a fixed 30 second limit. It is inherited from the parent's remaining clock with a 30 s cleanup reserve, has a 60 s minimum when inherited, and is unset when the parent has no clock and the caller passes no deadline. Short budgets reserve a usable final-answer turn, expiry hard-stops a still-running child as a deadline failure, and a parent can extend a live local child within its own remaining clock. The 30 s revocation and parent-close stop grace and the 30 s cleanup reserve remain separate timers.
