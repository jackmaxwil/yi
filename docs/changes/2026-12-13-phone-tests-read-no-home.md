---
version: 0.1479.0
issue: Closes #2953
shares: #2867 moves app()'s fields into spec(); this only makes app's setup native-only, a two-line merge
shares: #2966 moves app()'s fields into spec(); this only makes app's setup native-only, a two-line merge
shares: #2968 moves app()'s fields into spec(); this only makes app's setup native-only, a two-line merge
shares: #2973 moves app()'s fields into spec(); this only makes app's setup native-only, a two-line merge
shares: #2943 rewrites setup's doc line and adds paired hosts; this drops only the test clause from that line
shares: #2980 edits other parts of start.rs; this touches only setup's doc line
shares: #2981 edits other parts of start.rs; this touches only setup's doc line
---
The phone app's tests no longer read or write the saved projects in the real home. `yi_phone::root::app` now takes `native`, and only the native app runs the start hook that reads `~/Library/Application Support/yi-phone/settings.json` and joins a host by itself, the rule Yi Desktop already keeps for its own files. A test brings its own link, as before, and its settings stay in memory for the run. `a_fresh_phone_types_a_folder_on_the_host_and_starts_a_session_there` failed with "a field for a folder on the host" on any machine whose phone settings held a project, including one left by its own earlier run, because the New chat screen then offered that project instead of a folder field. It also wrote `/srv/tally` into the real settings file when run outside a scratch home.
