---
version: 0.1443.0
shares: #2908 its cut rows and this repair both edit crates/console/src/app/mouse.rs, at different functions
shares: #2911 its docs quote a work address, so it also edits scripts/mirror/replace.txt
shares: #2920 its child pane adds a press arm and this repair moves the block that runs after the dispatch
raise: crate console +4
---
The console's press handler is two functions again, so `crates/console/src/app/mouse.rs` keeps its longest function under the 150-line ceiling: `press` keeps the hit dispatch, and the pane, split and drag handling that ran after it is now `press_background`. A press behaves exactly as before; the file's longest function was 155 lines against a 150-line ceiling.

The public mirror no longer carries a contributor's work address. The intake's own case-folding note quoted one twice, once in the 0.1438.0 changelog row and once in its change file, and `check_public_surface` refuses any tracked text that matches the mirror's work-address pattern, so every landing that merged main inherited a red guardrails lane. `scripts/mirror/replace.txt` substitutes the address in both places now, the way it already substitutes the other work address.

