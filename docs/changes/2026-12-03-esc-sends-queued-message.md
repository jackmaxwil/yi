---
version: 0.1292.0
decisions: D779
issue: Refs #2479
decision: Esc on a running turn with a message queued behind it interrupts the turn and runs that message next, once; over ACP it is `session/cancel` with `_meta.yi.sendQueued`, which still drops the `_yi/queue` prompts as every cancel does, and the run it stops reads no steer at its last boundary | the user's ask: "Pressing esc with a message queued should immediately interrupt and send the message"; the stopped run had taken the message into its own transcript and ended without answering it | send no `sendQueued` from the TUI and the console, which makes Esc the old two-press abort
ledger~: TUI | `pane_scroll::a_thoughts_row_leads_the_call_under_it`, T1) | `pane_scroll::a_thoughts_row_leads_the_call_under_it`, T1); Esc on a running turn with a message queued behind it interrupts the turn and runs that message as the next turn, a second Esc only arming the hint, while a plain cancel starts nothing (`input::escape_with_a_queued_message_interrupts_to_send_it_once`, T0; `acp_protocol::only_a_cancel_with_send_queued_runs_the_steer_as_its_own_turn`, T2)
cut: none crates/runtime/src/session/run.rs
raise: comments +10, crate runtime +80, crate tui +8, crate types +9, tests +113
---
Pressing Esc while a message is queued behind a running turn now interrupts the turn at once and runs the message as the next turn, instead of arming a second Esc that only aborts and leaves the message waiting. With nothing queued, Esc still needs a second press to abort, and a second Esc after the send only arms that hint, so a habitual double press cannot stop the turn the message opens.

The TUI sends `Command::InterruptToSend`, which calls `AgentSession::interrupt_to_send`; the console carries it as `session/cancel` with `_meta.yi.sendQueued: true` (a new `AcpRequestYiMeta` field), and the worker's cancel halts any open check, cancels the client's cells and host waits, and drops the `_yi/queue` prompts exactly as a plain cancel does (D706 stands). The session marks the run to resume and fires its interrupt; the stopped run reads no steer at its last boundary, and its end starts the queued user steer. A run start whose signal reset erased the interrupt drops the mark with it, so an interrupt that stopped no run (a compaction held the session) does not outlive it. A plain abort is unchanged.
