---
issue: Closes #2397
growth: +190 collapsing Antigravity's per-tier model IDs into per-family entries with thinking_level_map wire resolution; weighed keeping separate tiered IDs with reasoning disabled (would clutter /model and break effort shortcuts)
raise: crate ai +172, crate runtime +18, tests +132
cut: none crates/ai/src/cloudcode/catalog.rs
---

Collapse Antigravity's per-tier model IDs (`-low`, `-medium`, `-high`, `-xhigh`) into one catalog
entry per model family (`antigravity/gemini-4-neon`, `antigravity/gemini-4-hydrogen`, etc.) with
`thinking_level_map` holding the host's wire IDs for the advertised tiers only. `cloudcode`
resolves the tiered wire model ID from the selected effort without sending a second conflicting
`thinkingLevel`, `catalog::SCHEMA` bumps to 3 so existing caches refresh automatically, and
`discover::resolve_in` keeps saved tiered IDs resolving to their family.
