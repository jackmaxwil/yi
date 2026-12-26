---
version: 0.1608.0
decisions: D935
issue: Closes #3222
raise: tests +228, crate runtime +24, crate acp +43
ledger+: desktop app | a message copies as it was written, whole, from a button under it that a finger always sees and a pointer brings up (`chat::pane::tests::acts::a_message_is_copied_whole_as_it_was_written_and_says_so_for_a_moment`, T0)
cut: none crates/runtime/src/rewind.rs
cut: none crates/runtime/tests/rewind_branch.rs
cut: none crates/runtime/tests/undo_to.rs
cut: none desktop/crates/core/src/reduce/cells.rs
cut: none desktop/crates/core/src/reduce/jobs.rs
cut: none desktop/crates/core/src/reduce/state.rs
cut: none desktop/crates/core/src/reduce/step/commands.rs
cut: none desktop/crates/core/src/reduce/step/tests/commands.rs
cut: none desktop/crates/core/src/reduce/threads.rs
cut: none desktop/crates/core/src/reduce/turns.rs
cut: none desktop/crates/panes/src/chat/composer/again.rs
cut: none desktop/crates/panes/src/chat/messages.rs
cut: none desktop/crates/panes/src/chat/pane/anchor.rs
cut: none desktop/crates/panes/src/chat/pane/tests/tree.rs
cut: none desktop/crates/panes/src/chat/pane/tree.rs
cut: none desktop/crates/panes/src/chat_doc/hover.rs
cut: none desktop/crates/panes/src/chat_doc/view.rs
cut: none desktop/crates/panes/src/compact.rs
cut: none desktop/crates/panes/src/trace/pane.rs
cut: none desktop/crates/phone/tests/journey.rs
shares: #3244 it draws a recap row in the same chat; two small conflicts, in commands.rs and turns.rs, are for whichever lands second
shares: #3237 it reads the recap in the reducer; the two branches merge without a conflict
shares: #3218 it keeps an answer that is edited later; the two branches merge without a conflict
shares: #3199 it saves files typed in the apps; two small conflicts, in step.rs and the phone journeys, are for whichever lands second
shares: #3141 it imports outside language work over many files, which the languages stage of #3210 replaces
ledger+: desktop app | a sent message is edited in the box and sent again from before it, on every app that shows the session, with nothing lost when it is refused (`chat::pane::tests::again::an_edit_goes_back_first_and_sends_the_new_words_once_the_server_has`, T0)
decision: an edited message goes back to before it only once Send is pressed, and the server is asked to go back first and given the words after it answers | the terminal goes back first and leaves the words in the box, so a person who changes their mind has already lost the later turns from view; here a cancel changes nothing, and a refusal finds the words still in the box | send `_yi/rewind` as the edit begins and let its unsent words fill the box
ledger+: desktop app | go back to before an answer, with the files or without, by its menu or the session tree, and fork from any stored message into the same pane (`chat::pane::tests::back::going_back_offers_the_terminals_two_choices_and_goes_to_before_the_prompt`, T0)
ledger+: desktop app | words typed while a turn runs join it as in the terminal, and one that still waits is edited, removed or taken back with Up (`chat::pane::tests::queued::return_puts_words_into_the_running_turn_and_up_takes_the_newest_back`, T0)
ledger+: desktop app | an answer's menu opens Trace on the turn it is in (`root::tests::trace::the_trace_of_an_earlier_answer_is_its_turns_not_the_newest`, T0)
ledger+: rewind while a turn runs | goes back to a branch that was left, not only up the branch it is on (`rewind_branch::a_branch_that_was_left_can_be_gone_back_to`, T0)
ledger+: ACP v2 server | a forked session is named after the one it is of, "Fork of …", so every client's list tells the two apart (`acp_protocol::a_committed_answer_forks_into_a_session_that_ends_at_it`, T0)
---
Every message in the Mac and phone apps has a Copy button in the row under it. A finger always sees it, at a size it can press; on a Mac it comes up under the pointer and moves nothing. It copies the words as they were written, Markdown and all, and a message drawn short is still copied whole. The button says "Copied" for a moment.

"Copy as text" in a message's menu does the same, for your own messages too. The strip over a reply in Just chat copied only one paragraph and now copies the reply.

Your own messages also have an Edit button. It puts the words and pictures of the message back in the box, under a line that says it is an edit. Send takes the conversation back to before that message and sends the new words there; files on disk stay as they are. Cancel, or Escape, brings back what was in the box. The message's pictures stand under that line and can be taken off one by one. While a turn runs the button is dim and says why. Once Send is pressed Escape does nothing until Yi has answered. If Yi refuses, or another app went on with the conversation meanwhile, the words stay in the box and the reason is over it.

After going back, the chat shows only the messages of the branch it is on, as the terminal does. It used to go on showing the ones gone back past. They are still in the session tree, and the files they changed are still listed in Changes, since those files are as Yi left them. The summary Yi writes of what was left is dropped when a new turn has begun meanwhile: it could land between a tool's call and its result, and the next reopen then had lost the result. Putting the files back too, or picking another model, does not drop it.

"Go back to before this answer" in an answer's menu asks over the box what goes back: the conversation, or the conversation and the files, and the files only after one more press. The words of the prompt it goes back past return to the box when it is empty; a draft in it stays, as in the terminal. In the session tree Return goes back to the picked entry, as does a second click on it; a finger taps an entry once, pages with Up and Down and has a Close button. An entry of a branch that was left can be gone back to as well, in the terminal too: the tree listed it, and Yi refused it with "the new leaf is not on the main branch".

"Fork from here" is in the menu of your messages and of answers. The fork opens in the same pane, and on a phone in place of the chat: from before a message of yours, whose words are in its box, or from after an answer. The line over the box says "Forked. The first chat stays as it is", and Yi names the new session "Fork of" the one it is of, which every client's list shows; they used to share one name. What Yi refuses is said over the box in plain words, without an entry's id, and the session stays as it is. A Yi too old to fork or go back is named as that.

On a phone the row of buttons under a message is 28 points high and stands close to it. The buttons still take a finger's 44 points, out of the message's own margin and the space below it.

While Yi works, Return sends your words into the running turn, as it does in the terminal, and Yi reads them at its next step. They used to wait for the turn's end. Until Yi has read them they stand over the box as "joins this turn". If the turn ends before it reads them, the app takes them back and sends them as the next prompt, once each and in order; Yi used to keep such words unread until somebody wrote again. A message with something attached still waits for the turn's end, as "queued". Each message that waits has Edit and Remove beside it, and Up in an empty box takes the newest back. If the turn read it first, the line over the box says so. A press there leaves a phone's keyboard up, so the lines do not move under the finger. Stop still keeps what was waiting until you send it. A Yi from before 7 December cannot give words back: the row then says "read with your next message".

"Show the trace of this answer" in an answer's menu used to do nothing. It opens Trace on the turn the answer is in; when a new turn begins, Trace shows that one. On a phone, Back returns to the chat where it was left, however long its answers are.

An older answer that begins with the same words as the one being written stays whole. It was cut to the words the new one had shown, until the turn ended. An answer being written also stays on screen when the connection falls and returns during it; it stands still at the words that had come, and is whole at its end. It used to vanish until then.
