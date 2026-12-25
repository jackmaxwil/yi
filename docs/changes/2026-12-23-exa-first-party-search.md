---
version: 0.1596.0
decisions: D932
issue: Closes #3202
decision: Exa is Yi's first-party SearchProvider behind web_search when an Exa key resolves; with no key, today's search path stays | first-party search needs the user's own Exa key, stored by yi login, and a missing key must not change today's tool | remove ExaSearch and the key check in web_search_provider
growth: +448 weighed deleting ExaErrorBody, skipping webSearch.provider, and leaving userIdentifier unset
raise: tests +491, crate ai +253, crate cli +15, crate oauth +1, crate runtime +65, crate types +114
ledger~: web_search (OpenRouter server search) | the search model's provider's own server search | Exa when an Exa key resolves, else the search model's provider's own server search
cut: none crates/runtime/src/web_search.rs
cut: none crates/tools/tests/tools.rs
cut: none docs/YI_DESIGN.md
shares: #3199 that draft adds `pub mod draft`, ACP draft rows, and editor cases in the console drive test; this branch adds `pub mod exa`, `EXA_API_KEY`, §7.9, and one short-socket line in that drive test
shares: #3141 that draft adds language-server modules and console drive cases; this branch adds `pub mod exa` and one short-socket line in the console drive test
---
`web_search` now calls Exa directly when `yi login exa` or `EXA_API_KEY` supplies a key. The tool name stays `web_search`. With no key, search follows today's path. A refused Exa key fails and does not fall back. The key stays in the credential store, never in `config.json`.
