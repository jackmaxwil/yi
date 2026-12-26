---
issue: Closes #3222
ledger+: desktop app | a message copies as it was written, whole, from a button under it that a finger always sees and a pointer brings up (`chat::pane::tests::acts::a_message_is_copied_whole_as_it_was_written_and_says_so_for_a_moment`, T0)
cut: none desktop/crates/panes/src/chat/messages.rs
cut: none desktop/crates/panes/src/chat_doc/view.rs
cut: none desktop/crates/phone/tests/journey.rs
ledger+: desktop app | a sent message is edited in the box and sent again from before it, on every app that shows the session, with nothing lost when it is refused (`chat::pane::tests::again::an_edit_goes_back_first_and_sends_the_new_words_once_the_server_has`, T0)
decision: an edited message goes back to before it only once Send is pressed, and the server is asked to go back first and given the words after it answers | the terminal goes back first and leaves the words in the box, so a person who changes their mind has already lost the later turns from view; here a cancel changes nothing, and a refusal finds the words still in the box | send `_yi/rewind` as the edit begins and let its unsent words fill the box
---
Every message in the Mac and phone apps has a Copy button in the row under it. A finger always sees it, at a size it can press; on a Mac it comes up under the pointer and moves nothing. It copies the words as they were written, Markdown and all, and a message drawn short is still copied whole. The button says "Copied" for a moment.

"Copy as text" in a message's menu does the same, for your own messages too. The strip over a reply in Just chat copied only one paragraph and now copies the reply.

Your own messages also have an Edit button. It puts the words and pictures of the message back in the box, under a line that says it is an edit. Send takes the conversation back to before that message and sends the new words there; files on disk stay as they are. Cancel, or Escape, brings back what was in the box. While a turn runs the button is dim and says why. If Yi refuses, or another app went on with the conversation meanwhile, the words stay in the box and the reason is over it.

After going back, the chat shows only the messages of the branch it is on, as the terminal does. It used to go on showing the ones gone back past. They are still in the session tree.
