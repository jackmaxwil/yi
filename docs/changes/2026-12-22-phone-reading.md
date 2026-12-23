---
version: 0.1580.0
decisions: D920
issue: Closes #3171
decision: the desktop and phone apps draw a turn's final reply while its `answer` call is being written, before the host has judged it, and take it back when the call's result says it is held or failed | the owner, 2026-12-22, on the phone app: "chat text is not streaming. should be live streaming"; most turns end in that call, so without its words a reply appeared whole, tens of seconds after its first word; the terminal goes on waiting for the stored reply | delete `Said::answer` and the `answer` arm of `Transcript::grow` in `desktop/crates/core/src/reduce/`; no stored shape depends on it
shares: #3167 both add one call to the phone's poll in root.rs and a sentence to architecture.md, in different places; the two merge unaided in the dogfood build
shares: #3165 both touch the phone's root.rs in different places; the two merge unaided in the dogfood build
cut: none desktop/crates/panes/src/changes/pane.rs
cut: none desktop/crates/panes/src/changes/pane/lines.rs
cut: none desktop/crates/panes/src/chat/messages.rs
cut: none desktop/crates/ui/src/code/view.rs
ledger~: desktop app | `start::far::tests::direct::an_untracked_file_the_host_sends_as_a_patch_is_a_change_row`, T0) | `start::far::tests::direct::an_untracked_file_the_host_sends_as_a_patch_is_a_change_row`, T0); a turn's final reply is drawn as its `answer` call is written and taken back when the host refuses it, a long note and a phone's plan are one line until pressed, and a phone's keyboard goes away on a tap, a drag of the conversation or its button (`chat::pane::tests::the_final_reply_is_drawn_as_its_call_is_written`, `chat::pane::tests::a_refused_reply_is_taken_back`, `chat::pane::tests::a_long_note_is_one_line_until_it_is_pressed`, `chat::pane::tests::plan::a_phones_plan_is_one_line_until_it_is_opened`, `root::tests::the_keyboard_goes_away_on_a_tap_or_its_button`, `root::tests::a_drag_of_the_conversation_puts_the_keyboard_away`, T0)
---
A phone's screen holds more and its replies stream. The body is 14 points, not 16, and code in
files, diffs and chat blocks is 11 on a 16 line; the pressable lines of a conversation are 32
points tall, and everything else a finger presses stays 44. An iPad is unchanged. The plan over
the composer is one line on a phone, with the question that waits on it, and a press opens it.

A turn's final reply is drawn as its `answer` call is written, on the Mac and the phone, and is
taken back when the host refuses it. A long note, such as the names a revived Python kernel has
back, is one line until it is pressed.

The keyboard goes away on a drag of the conversation, on a tap, and by a button beside the
composer's plus and at the end of a shell's key row. Changes parses a patch once for as long as
it does not change, and its bar holds a phone's Merge button whole: with 40 files and 300 chat edits a redraw went from 2.4 ms to 1.0 ms.
