---
version: 0.1588.0
decisions: D924, D925
issue: Closes #3184, Closes #3185
decision: a phone's bar is five tabs that never move, Chat, Changes, Terminal, Browser and All, and keeps no record of the panels used | the owner, 2026-12-22, choosing over the bar that followed use (D890): "Keep all five tabs fixed"; a tab that moves has to be looked for each time | restore `settings/store/bar.rs` and the slots it kept from this change's parent; the `phone.bar` key it wrote is ignored, not migrated
decision: the desktop and phone apps pace a reply's words as the terminal does, whole words at what waits over the gap between bursts, and show reasoning while it is written, folded to its line once the answer starts | the owner, 2026-12-22: "Why is text streaming markdown, tool calls, the chat scroll back on desktop and IOS not buttery smooth like in TUI", and of reasoning, "i want that same behavior on ios and desktop"; a burst was drawn whole in one frame, 120 bytes measured | delete `chat/pace.rs` and its two poll calls, and `messages::thinking`; nothing stored depends on either
shares: #3141 it moves the sky's drawing through the same views; that draft waits on its engine change and merges main when it goes on
cut: desktop/crates/core/src/settings/store/bar.rs | pub const BAR: &str = "phone.bar"; | the owner, 2026-12-22: the five tabs are fixed, so nothing records which panel was used
cut: desktop/crates/panes/src/compact.rs | const SLOTS_SHOWN: f32 = (SLOTS + 2) as f32; | the bar's places no longer follow use
cut: none desktop/crates/panes/src/settings/pane/groups.rs
cut: none desktop/crates/panes/src/chat/composer.rs
cut: none desktop/crates/app/src/shell/view/tests/phone.rs
cut: none desktop/crates/app/src/shell/view/scenes.rs
cut: none desktop/crates/core/src/reduce/turns.rs
cut: none desktop/crates/panes/src/chat/composer/rewrite.rs
cut: none desktop/crates/panes/src/chat/messages.rs
cut: none desktop/crates/panes/src/new_chat/view.rs
cut: none desktop/crates/panes/src/settings/pane/controls.rs
cut: none desktop/crates/panes/src/settings/pane/tests.rs
cut: none desktop/crates/panes/src/thread_list.rs
cut: none desktop/crates/phone/src/hosts.rs
cut: none desktop/crates/phone/src/root.rs
cut: none desktop/crates/phone/src/root/tests.rs
ledger~: desktop app | the bar pins Changes and Terminal and only its last slot moves | the bar is five tabs that never move, a phone's sessions list has a search field and New chat's box with its folder, a row says on a second line why it is not idle, and a phone's Send sends what is written while a turn runs (`shell::view::tests::phone::the_bar_is_five_tabs_a_fifth_of_it_each_whatever_the_host_offers`, `root::tests::list::a_chat_typed_under_the_list_starts_in_the_folder_picked_there_and_opens`, `shell::view::tests::phone::a_row_says_why_it_is_not_idle_and_opening_it_clears_its_dot`, `shell::view::tests::rewrite::a_phones_button_sends_what_is_written_while_a_turn_runs`, T0)
ledger~: desktop app | a thought in the chat is one line a press opens to the whole thought in place | a reply's words are paced as the terminal paces them (`a_burst_of_words_is_paced_out_and_moves_the_page_smoothly`), a thought is read while it is written and folds once the answer starts (`chat::pane::tests::a_thought_is_read_as_it_is_reasoned_and_folds_once_the_answer_starts`), and is then one line a press opens to the whole thought in place
ledger~: desktop app | picks off, short, medium or long, Return has Yi rewrite the draft | picks off, short, medium or long, in New chat too, Return or Send has Yi rewrite the draft
---
A phone's sessions list is where a chat starts: New chat's box sits under the rows with the folder
it starts in, and a search field is over them. A session that waits, runs or has an answer nobody
has opened says so on a second line, its dot clears when it is opened, and an idle one carries no
ring. The five tabs never move. Text fades out under the header and the box, the box is rounder
with a faint outline, Settings has wider margins and shorter groups with no unclear values, and the
computer is named over the list, and over a chat only while its link is down.

Improve runs from Send as well as Return, in New chat too, and a rewound prompt is put back in the
box. On a phone the one button sends what is written while a turn runs, and stops the turn when the
box is empty.

Reasoning is read while it is written, on the Mac and the phone, and folds to "Thought · 12 s ·
2.9K chars" once the answer starts. A reply's words are paced as the terminal paces them: with a
burst of 120 characters every 0.4 s, the most one frame adds went from 120 bytes to 27.
