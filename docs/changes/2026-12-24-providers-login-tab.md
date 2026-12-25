---
issue: Refs #3211
growth: +363 weighed moving search pick into runtime and dropping the cli bind-once copy
raise: tests +294, crate acp +16, crate ai +74, crate console +70, crate runtime +233, crate tui +2, crate types +25
ledger+: console settings pane | a Providers tab lists each login id as missing or already set, names the source, and pastes a key into the login store; clients never see the key
cut: none crates/cli/src/roles.rs
cut: none crates/ai/src/search.rs
cut: none crates/console/src/settings.rs
cut: none crates/oauth/tests/codex_login.rs
cut: none desktop/crates/panes/src/settings/pane/manage.rs
---
Settings → Providers lists each login id as missing or already set, names the source, and pastes a key into `~/.yi/providers/tokens`. The next search in an open session uses the new key. Clients never see the key.
