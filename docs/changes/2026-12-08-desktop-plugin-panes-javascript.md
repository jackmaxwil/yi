---
version: 0.1377.0
decisions: D828
issue: Refs #2789
decision: Yi Desktop's plugin panes are JavaScript run in upstream Rune's `rune-psychoscript` engine, and the Rune fork carries no Luau crate | the owner, 2026-12-08: "Go with Rune's Psychoscript Javascript engine. Drop the python duplication. Drop Luau"; upstream removed `rune-luau` for this engine, which is pure Rust with no unsafe code and has tests of its own, and a Python path for the same pieces would repeat what the kernel already draws in a session | restore `crates/rune-luau` from fork commit `4600de8f` and the `pane.luau` host of this change's parent
ledger+: desktop app | ; a plugin pane is a folder of `plugin.json` and `pane.js`, JavaScript run sandboxed in Rune's `rune-psychoscript` with no file, process, socket or clock, whose `view(ctx)` returns the pieces the app draws (`script_pane::pane::tests::a_script_finds_no_clock_process_socket_or_file_module`, `script_pane::pane::tests::a_script_that_fails_shows_its_line_over_the_last_picture`, `script_pane::pane::tests::a_script_that_loops_forever_is_stopped_and_says_so`, T0)
cut: none desktop/Cargo.lock
cut: desktop/crates/panes/src/script_pane/host.rs | use rune_luau::mlua::{self, Lua, Table}; | plugin panes run JavaScript in rune-psychoscript; the Luau host and its mlua bindings are gone with the engine
cut: desktop/crates/panes/src/script_pane/pane/fixtures/pane.luau | local pane = require("@yi/pane") | the fixture is pane.js now
cut: none desktop/crates/panes/src/script_pane/pane/fixtures/pane.v6.luau
cut: none desktop/crates/panes/src/script_pane/pane/library.rs
cut: none desktop/crates/panes/src/script_pane/pane/tests.rs
cut: none desktop/crates/app/src/shell/view/tests/outside.rs
---
Yi Desktop's plugin panes are now written in JavaScript. A plugin is still a folder under
`panes/` holding `plugin.json` and one script, which is now `pane.js` where it was `pane.luau`;
its `view(ctx)` still returns the same pieces (stat, spark, table, list, tree, button, code, log)
through the same `ctx` (granted web addresses, the pane's store, the app's feeds), and the app
still reloads it on save and keeps its store.

- The script runs in `rune-psychoscript`, the sandboxed JavaScript engine upstream Rune replaced
  its Luau crate with. It has no file, process or socket API; the app takes `Date` and
  `performance` away as it took Luau's `os`, so a view is a function of what it fetched.
- A script that fails names its line as before, read from the engine's stack:
  `pane.js:6: TypeError: Cannot read properties of undefined (reading 'count').`
- A script that never returns is stopped at 250 ms and says
  "The program ran longer than 250ms without awaiting."
- "Build a pane…" and "Copy for Yi" tell Yi the JavaScript shape.
- The Rune fork drops the Luau crate it had restored, so it is upstream plus the titlebar and
  pacing patches. The lock file loses `mlua`, `mlua-sys` and the C++ `luau0-src`, and gains
  `psychoscript`, `rune-psychoscript` and the `oxc` parser family it compiles with, about forty
  pure-Rust crates.

A `pane.luau` written for the old engine no longer loads; none shipped and the owner has none.
