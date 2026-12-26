---
issue: Closes #3220
cut: desktop/crates/core/src/command/by_kind.rs |                     plain(FILE_CHANGES, "What this thread changed in it", Icon::Diff), | the same row is now the one word Changes, and the rows nothing carried out are gone from a file's menu
cut: desktop/crates/panes/src/files/pane/copy.rs | //! The line over a thread's files that says which copy of the project they are. | the owner does not want the line; the menu's Project folder row, checked while it is shown, does its work
cut: desktop/crates/panes/src/files/pane/tests.rs | fn panes_on_the_agents_checkout_say_so_and_can_show_the_project_folder() | the foot it tested is gone; `a_files_menu_shows_the_project_folder_and_one_word_says_it_does` holds the row that took its place
cut: desktop/crates/panes/src/compact.rs | /// The session's state in a word, for the right of the top row. Idle says nothing. | the word moved the name off the middle; `compact/top.rs` draws the row, and the dot carries the state
cut: none desktop/crates/ui/src/menu/context.rs
cut: none desktop/crates/panes/src/files/pane.rs
cut: none desktop/crates/ui/src/code/view/tests.rs
---

A file on the phone has one row over it: its whole path, find, and a menu of three dots. The
words that stood there, and the line under the file that said whose copy it is, are gone. History,
Changes, Outline, Problems, Go to symbol, Project folder, Restart and Copy path are rows of the
menu every app shares. A tap on the text begins typing at the letter under the finger, so there is
no Edit button, and a keyboard attached to an iPad types straight in. The chat's name stands in the
middle of the screen with its state's dot before it.

The first sign of the row opens the files list with the file found and in view, and back returns to
the file at the lines the reader left, with the words that were not saved.

Find opens from the row, in a file that is only read too. It says which match of how many, keeps
the match over the keyboard, and "All files" takes the same words and switches to the search panel.

A finger that drags over the text opens nothing where it lifts, and a file shows the empty line
after its last line end before typing begins, so no line comes or goes with the first tap.
