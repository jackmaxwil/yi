---
version: 0.1667.0
issue: Closes #3340
shares: #3284 both edit docs/YI_DESIGN.md: #3284 adds the start pack near lines 420 and 892, this branch adds the palette near line 1641, so git merges them unaided
raise: tests +91, comments +7, crate console +85, crate tui +21, crate types +4
cut: crates/console/src/start.rs | fn keys_rows(app: &App, list: &[(Action, &str)], theme: &Theme) -> Vec<Row> { | the hint row and the header row already show these keys, so an empty pane listed each action twice
cut: crates/console/src/header.rs | ("⌕", "Search", keys::Action::Search), | the palette searches files now, so the header needs no second way in
cut: crates/console/src/header.rs | ("▷", "Tests", keys::Action::Tests), | the owner asked for little-used buttons to go; its key and its palette row stay
cut: crates/console/src/keys.rs | (Action::Search, "search", 1), | the palette's own hint says it searches
cut: crates/console/src/keys.rs | (Action::ToggleDiff, "diff", 4), | the header row has the Diff button
cut: crates/runtime/src/todo/coupling.rs | rung == 1, | the reminder is written for the model, and a held one repeats the whole answer
cut: none crates/console/src/app/search.rs
cut: none crates/console/tests/chrome.rs
cut: none crates/console/tests/drive.rs
ledger~: console editor and viewers | the keys that start work as click targets in the header buttons' table (palette, new session, split, files, notebook, keys) and, in a chat, the five newest named sessions with their age, a press on one opening it (`drive::an_empty_chat_shows_the_start_screen_and_a_replayed_one_does_not`, `chrome::an_empty_notebook_shows_start_rows_that_a_press_works`) | one line saying what to do and, in a chat, the five newest named sessions with their age, a press on one opening it; it names no key, since the hint row and the header row already do (`drive::an_empty_chat_shows_the_start_screen_and_a_replayed_one_does_not`, `chrome::an_empty_screen_shows_each_action_once`)
ledger+: project search and replace | the command palette searches the same files as it filters commands and chats: the first eight lines found, each opening its file there, and a row that hands the words to the search pane (`search_wire::the_palette_finds_a_line_opens_it_and_hands_its_words_to_the_search_pane`, T2)
---
**One place per action, and no internal notes in a chat.** An empty chat listed six keys that the
hint row and the header row already showed. It now shows one line and the recent sessions. Search and
Tests leave the header row, and Search, Tests and Diff leave the hint row; each keeps its key and its
palette row, and Diff keeps its button.

The command palette is also the search. From two letters on it finds text in the folder's files under
the matching commands and chats. Enter on a line opens the file there, and Enter on "search files for"
opens the search pane with the same words, where replace is.

The reminder that sends the agent back to unfinished todos or an unfinished plan is no longer drawn.
It was meant for the model, and when an answer was held back it repeated the whole held answer. Saved
sessions that stored it as shown hide it too. A plan step whose name was cut to fit ended in eight
characters of a digest; it ends in an ellipsis now.
