---
version: 0.1139.0
issue: Closes #2397
growth: +210 collapsing Antigravity's per-tier model IDs into per-family entries with thinking_level_map wire resolution; weighed keeping separate tiered IDs with reasoning disabled (would clutter /model and break effort shortcuts)
cut: none crates/ai/src/cloudcode/catalog.rs
raise: crate ai +192, crate runtime +18, tests +152
---

Collapse Antigravity's per-tier model IDs (`-low`, `-medium`, `-high`, `-xhigh`) into one catalog
entry per model family (`antigravity/gemini-4-neon`, `antigravity/gemini-4-hydrogen`, etc.) with
`thinking_level_map` holding the host's wire IDs for the advertised tiers only. `cloudcode`
resolves the tiered wire model ID from the selected effort without sending a second conflicting
`thinkingLevel`, `catalog::SCHEMA` bumps to 3 so existing caches refresh automatically, and
`discover::resolve_in` keeps saved tiered IDs resolving to their family.
