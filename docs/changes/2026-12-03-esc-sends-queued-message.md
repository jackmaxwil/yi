---
issue: Refs #2479
shares: #2602 both edit crates/acp/src/lib.rs in different places: this replaces the `session/cancel` arm with one call, #2602 changes the launch words and replay elsewhere in the file
shares: #2600 both edit crates/tui/src/app/bridge.rs in different places: this adds one `Command::InterruptToSend` arm after `Command::Abort`, #2600 changes the roster setup near the top
shares: #2599 both edit crates/tui/src/input.rs in different places: this adds a queued-message branch inside `handle_escape`'s `app.running` block, #2599 adds a guard above `app.focused` in the same function
shares: #2596 both edit crates/tui/src/input.rs in different places: same as #2599, a guard above `app.focused` against a branch inside `app.running`
cut: none crates/tui/src/input.rs
raise: crate acp +8, crate console +6, crate runtime +47, crate tui +7, tests +54, comments +6
---
Pressing Esc while a message is queued behind a running turn now interrupts the turn at once and sends the message, instead of arming a second Esc that only aborts and leaves the message waiting. With nothing queued, Esc still needs a second press to abort. The TUI and the console send a new `Command::InterruptToSend`, which the console carries as `session/cancel` with `sendQueued: true`; the session stops the run and its end starts the queued steers (`AgentSession::interrupt_to_send`).
