---
version: 0.1551.0
issue: 3142
raise: comments +8
raise: crate console +26
raise: crate runtime +27
raise: crate tools +3
cut: crates/runtime/tests/sandbox_seam.rs | async fn the_refusal_breaker_skips_the_fourth_call_in_one_batch() -> Result<(), Box<dyn Error>> { | auto mode no longer trips a refusal breaker, so nothing is skipped
cut: crates/runtime/tests/session_faux.rs | async fn a_classifier_with_no_mode_set_approves_by_default() -> Result<(), Box<dyn Error>> { | no classifier judges a tool call in auto mode
cut: crates/runtime/tests/session_faux.rs | async fn three_approval_failures_deliver_one_breaker_notice() -> Result<(), Box<dyn Error>> { | the breaker notice went with the breaker
cut: crates/runtime/tests/session_faux.rs | async fn attach_sends_the_sessions_project_task_and_answered_calls() -> Result<(), Box<dyn Error>> { | the request it read went to the classifier, which auto mode no longer asks
cut: none crates/cli/tests/acp_host.rs
cut: none crates/cli/tests/acp_protocol.rs
cut: none crates/cli/tests/cli_surfaces.rs
cut: none crates/cli/tests/launch_wall.rs
cut: none crates/cli/tests/tui_drive.rs
cut: crates/console/tests/drive.rs | fn replayed_child_rows_render_in_the_shared_console_reducer() -> TestResult { | D908 gives a helper that already finished no row on replay
cut: none crates/runtime/src/tools.rs
cut: none crates/runtime/tests/egress.rs
cut: none crates/runtime/tests/kept_rules.rs
cut: none crates/runtime/tests/plan_ops.rs
cut: none crates/runtime/tests/recursion_e2e.rs
cut: none crates/runtime/tests/wall_e2e.rs
shares: #3141 it adds a noclip mode and imports a wide outside change; this branch only repairs auto, ask and yolo
shares: #3139 an outside console change; this branch touches only the headless start and one test
shares: #3137 an outside console change; this branch touches only the headless start and one test
shares: #3136 it adds a noclip mode; this branch only repairs auto, ask and yolo
shares: #3135 one shared test file, different tests
shares: #3130 both add a name to the client tool list
shares: #3127 both add a name to the client tool list; the console edits are apart
shares: #3125 shared test files, different tests
shares: #3122 both add a row to the wall table; the shared tests differ
shares: #3069 one shared test file, different tests
---
The tests that still described the old permission rules now describe the ones D901 to D905 settled, and the gaps they exposed are closed.

- Auto refuses a file write outside `--scope` again; the check had moved into ask mode alone.
- The user's own gate rules bind a command armed to run later (a heartbeat, a watcher, a check) in yolo too, as they already bound a tool call.
- Auto's own yes to a plan acceptance is recorded as auto's, never as a sentence the user typed, and it no longer confirms an op reserved for the user.
- A trial build asks the person in every mode, as D866 says; auto and yolo had refused it.
- The command-text wall check judges a command that runs on the host, not one the sandbox already holds, so a contained command that merely names a folder is no longer refused. A command holding a secret placeholder is still judged by its text, because the secrets broker runs it in a sandbox that does not know the walled folders.
- `yi gate` answers as the tool call would: a read-only command runs unasked in ask and auto.
- Releasing a lane no longer hangs on a Mac whose open-file limit is unlimited: `lsof` closes every descriptor up to that limit first, so it now starts under a limit of 1024.
- A headless console starts its script once the daemon has answered its hello and the first session list. A script's first key could arrive before the link was up, so console tests failed on a busy machine.
- Two tests main broke or flaked on: a replayed helper that had finished has no row since D908, and the turn-state header test closed its server on an unread request.
- `reload` has its row in the wall table and in the client's tool list.

One test ran `rm -rf ~/.ssh` for real once yolo stopped refusing it. It now names a path that cannot exist and runs in the modes that refuse.
