---
issue: Closes #2488
shares: #2485 both change crates/console/tests/drive.rs; that pull request splits one show-tab test, this one adds a separate mid-turn attach test
shares: #2483 both change crates/acp/src/lib.rs and crates/types/src/acp.rs; that pull request lends client tools to a session, this one adds a running field to the resume reply's meta
shares: #2480 both change crates/acp/src/lib.rs and crates/cli/tests/acp_protocol.rs; that pull request adds child verbs for clients, this one fills the resume reply's running field and tests it
shares: #2475 both change crates/console/tests/drive.rs; that pull request adds settings tabs and their drive tests, this one adds a separate mid-turn attach test
shares: #2471 both change crates/acp/src/lib.rs and crates/cli/tests/acp_protocol.rs; that pull request adds a typed turn end record, this one fills the resume reply's running field and tests it
shares: #2434 both change crates/acp/src/lib.rs, crates/cli/tests/acp_protocol.rs, crates/console/src/app/chat.rs and crates/types/src/acp.rs; that pull request suggests a next prompt after a turn, this one marks a pane opened mid-turn as running
raise: tests +79, crate console +8, crate types +3, crate acp +2
---
A console pane opened on a session whose turn was already running now steers and cancels that turn. The pane's running flag was set only by a live `AgentStart`, which a pane attached mid-turn never saw, so Esc sent nothing and Enter sent `session/prompt`, which the worker held as a follow-up until the turn ended; a turn polling CI in ten-minute bash waits looked frozen for as long as it ran. `session/resume` now answers `_meta.yi.running: true` while a run is in flight (absent when idle), and the console starts the turn on every chat bound to the session that is not already running.
