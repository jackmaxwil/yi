---
issue: Closes #3222
ledger+: desktop app | a message copies as it was written, whole, from a button under it that a finger always sees and a pointer brings up (`chat::pane::tests::acts::a_message_is_copied_whole_as_it_was_written_and_says_so_for_a_moment`, T0)
cut: none desktop/crates/panes/src/chat/messages.rs
cut: none desktop/crates/panes/src/chat_doc/view.rs
---
Every message in the Mac and phone apps has a Copy button in the row under it. A finger always sees it, at a size it can press; on a Mac it comes up under the pointer and moves nothing. It copies the words as they were written, Markdown and all, and a message drawn short is still copied whole. The button says "Copied" for a moment.

"Copy as text" in a message's menu does the same, for your own messages too. The strip over a reply in Just chat copied only one paragraph and now copies the reply.
