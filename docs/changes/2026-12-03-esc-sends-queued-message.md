---
issue: Refs #2479
raise: crate acp +8, crate console +6, crate runtime +47, crate tui +7, tests +54, comments +6
cut: none crates/tui/src/input.rs
---
Pressing Esc while a message is queued behind a running turn now interrupts the turn at once and sends the message, instead of arming a second Esc that only aborts and leaves the message waiting. With nothing queued, Esc still needs a second press to abort. The TUI and the console send a new `Command::InterruptToSend`, which the console carries as `session/cancel` with `sendQueued: true`; the session stops the run and its end starts the queued steers (`AgentSession::interrupt_to_send`).
