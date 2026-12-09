---
version: 0.1367.0
issue: Refs #2789
ledger+: desktop app | New chat keeps the window's top bar, its title "<project> / New chat" and its Panes button at the right, and its mode and model chips open their pickers; a pick there is held for the thread New chat makes, set on it before its first prompt, and never changes the thread shown before (`shell::view::tests::home::new_chat_keeps_the_top_bar_and_its_panes_button_at_the_right`, `shell::view::tests::home::new_chats_mode_model_and_project_chips_each_open_their_menu`, `shell::view::tests::home::a_pick_in_new_chat_sets_the_new_thread_and_leaves_the_shown_one_alone`, T0)
---
Yi Desktop's home view, New chat, drew only the sidebar and its own centred title row: the
window's top bar, with the sidebar toggle, the command box, the bell and the Panes button, was
not there. It is now, titled "<project> / New chat", over the sidebar and the page; the status
bar stays away, since New chat has no thread for it to describe.

The mode and model chips in New chat's box ("yolo", "DeepSeek V4.1 Flash 1017 · high") were
drawn with no press at all, so clicking them did nothing. They now open the same pickers the
chat pane's chips open, and so do the same chips in Just chat, which shared the dead drawing.
In New chat a pick is shown on the chip and kept for the thread its words make: the app sets
that thread's options as soon as the server has made it, before its first prompt. The thread
shown before New chat opened is left as it was.
