---
version: 0.1370.0
issue: Refs #2384
ledger+: desktop app | a thought in the chat is one line a press opens to the whole thought in place and a second press folds, as a tool step opens (`chat::pane::tests::a_press_opens_a_long_thought_whole_in_place_and_a_second_folds_it`, the `chat/thought` and `chat/thought-open` scenes, T0)
---
Yi Desktop's chat showed a thought as `Thought · ` and its first 160 characters, cut to one line, with no way to read the rest; the terminal UI shows the whole thought on Ctrl-O. Now a press on the thought's line opens the whole thought where it stands, and a second press folds it again, the way a tool step opens. The line keeps its place on screen as it opens.
