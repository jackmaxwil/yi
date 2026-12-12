---
version: 0.1381.0
decisions: D829
issue: #1908
growth: +935 the inventory, revision trust, local matcher, delivery path and diagnostics were weighed against a larger provider-backed router; the contrast DP and generalized intent parser were deleted instead
raise: crate cli +172
raise: crate runtime +752
raise: crate types +12
raise: tests +148
decision: local skill selection replaces provider-based skill selection | pointers remain the default, explicit loading works in preview, and only reviewed auto-load markers permit inference | `skills.routing: pointers` restores pointer behavior without restoring the removed trust checks
ledger=: local skill matching | 7.8 | preview | core | L | rare-anchor token matching, grouped match phrases and fielded BM25F recall with bounded profiles and explicit rival exclusions
ledger=: skill body loading | 7.8 | preview | core | M | explicit and reviewed inferred skills load complete authorized bodies within 8192 bytes
ledger=: skill routing diagnostics | 7.8 | live | core | S | `yi debug skills --match` and `--replay` explain local choices without injecting bodies
ledger=: skill revision trust | 7.8 | live | core | M | `yi trust skill` grants authority to an exact manifest revision with locked, atomic trust updates
ledger=: gate and staging tool notices | 7.8 | live | core | S | one-line, once-per-session notices follow piped gates and broad staging
cut: none crates/cli/src/args.rs
cut: none crates/runtime/src/ext/project.rs
cut: none crates/runtime/src/rewrite.rs
cut: none crates/runtime/src/skills.rs
cut: none crates/types/tests/settings.rs
cut: none docs/YI_DESIGN.md
cut: none docs/ledger-journeys.txt
cut: none evals/selftest.py
shares: #2656 independent skills.routing settings fields; this branch does not alter its settings work
shares: #2657 independent skills.routing config shape; this branch does not alter its config work
shares: #2635 unique forge selfcheck temporary names; this branch does not alter its review flow
---

Discover Ruler skills, bind skill authority to the exact manifest revision, and provide a local rare-anchor/BM25F matcher with bounded intent profiles and explicit rival exclusions. `yi debug skills --match` explains proposals and `--replay` replays distinct messages without injecting bodies.

In `preview`, an explicitly named trusted skill's complete body follows the user's message. In `auto`, inference additionally requires the skill's reviewed `auto-load` marker. Legacy pointers remain the default. Bundled `land`, `assess` and `debug` carry measured phrase groups, with only `land` marked for reviewed inference.

Skill grants use locked, atomic trust-file updates and are available as `yi trust skill <name>` and `yi trust revoke-skill <name>`. Gate pipelines and broad staging receive one-line, once-per-session tool-result notices.

