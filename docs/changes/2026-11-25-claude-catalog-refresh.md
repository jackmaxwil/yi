---
version: 0.1184.0
decisions: D637
issue: Closes #2412
decision: a session on any listed catalog provider also refreshes the `anthropic` catalog when it is stale (amends D128), and a refresh gives the adapter's effort ladder to new ids only | the owner asked for the Claude catalog to refresh by itself; a session on another provider never touched it, so five new Claude models were missing, and a refresh added an effort ladder to Haiku 4.5, Opus 4.5 and Sonnet 4.5, which carry none | drop `refresh_targets` in `crates/cli/src/catalog.rs` and restore the `known.and_then(..).or(ladder)` fallback in `refresh.rs`
cut: none crates/cli/src/catalog.rs
cut: none crates/ai/src/refresh.rs
shares: #2446 in crates/ai/src/refresh.rs and crates/cli/src/catalog.rs that pull request registers a provider in separate hunks; this one changes the effort ladder and the session-start refresh
shares: #2408 separate hunks: it changes the antigravity refresh and `yi catalog usage`, this changes the effort ladder and the session-start refresh; both append a test module to catalog.rs, so the later one keeps both
ledger=: model catalog refresh | 5 | core | M | S | a session on any built-in catalog provider refreshes that provider and `anthropic` in the background once stale (`catalog.refreshHours`), for the next process to read
raise: crate ai +18, crate cli +58, tests +132
---
The Claude catalog now refreshes by itself from a session on any built-in provider, once it is older than `catalog.refreshHours`. The bundled list gains Claude Fable 5.1 and 5.2, Opus 5.5, Sonnet 5.5 and Haiku 5.5, and follows models.dev's 200k context window for Sonnet 4.5. A refresh no longer adds an effort ladder to a known model that has none.
