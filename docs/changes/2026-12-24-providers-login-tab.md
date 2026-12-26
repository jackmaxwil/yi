---
version: 0.1597.0
issue: Refs #3211
growth: +375 weighed moving search pick into runtime and dropping the cli bind-once copy
raise: tests +351, crate acp +32, crate ai +74, crate console +70, crate runtime +229, crate tui +2, crate types +25
ledger+: console settings pane | a Providers tab lists each login id as missing or already set, names the source, and pastes a key into the login store; clients never see the key
cut: none crates/cli/src/roles.rs
cut: none crates/ai/src/search.rs
cut: none crates/console/src/settings.rs
cut: none crates/oauth/tests/codex_login.rs
cut: none desktop/crates/panes/src/settings/pane/manage.rs
shares: #3199 that draft adds notebook set-aside in navigator, `mod draft`, skip lines in nextest, draft rows in desktop state, and `_yi/draft` in the design; this branch adds a `providers` query, `mod manage_providers`, subprocess group names, LOGIN in Asked, and Providers sentences
shares: #3141 that draft adds language-server modules, a daemon rewrite, daemon_words run-before-assert lines, lsp test mods, lsp types, and design cuts; this branch adds `_yi/login` dispatch, a deadline wait, `mod manage_providers`, `AcpLoginParams`, LOGIN on the desktop request table, and Providers sentences
---
Settings → Providers lists each login id as missing or already set, names the source, and pastes a key into `~/.yi/providers/tokens`. The next search in an open session uses the new key. Clients never see the key.
