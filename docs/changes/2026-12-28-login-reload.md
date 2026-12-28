---
issue: Closes #3301
decision: a held credential is resolved again when the login file it was read beside has changed, as well as 30 s before it expires (widens D294) | after a cancelled login was replaced, every subagent of a running Yi sent the old token until a restart | `login_stamp` in `provider.rs`
cut: none crates/runtime/src/provider.rs
raise: comments +2, tests +63, crate ai +4, crate runtime +13
---
**A new login works at once.** Yi kept a login in memory until it expired, so after `yi login`
replaced a cancelled one, a Yi that was already running went on sending the old one and every
subagent failed with HTTP 401 until a restart. Each request now looks at whether the login file
changed and reads it again when it did.
