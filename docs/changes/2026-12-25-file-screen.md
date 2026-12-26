---
issue: Closes #3220
raise: crate console +65
raise: tests +44
cut: desktop/crates/core/src/command/by_kind.rs |                     plain(FILE_CHANGES, "What this thread changed in it", Icon::Diff), | the same row is now the one word Changes, and the rows nothing carried out are gone from a file's menu
cut: desktop/crates/panes/src/files/pane/copy.rs | //! The line over a thread's files that says which copy of the project they are. | the owner does not want the line; the menu's Project folder row, checked while it is shown, does its work
cut: desktop/crates/panes/src/files/pane/tests.rs | fn panes_on_the_agents_checkout_say_so_and_can_show_the_project_folder() | the foot it tested is gone; `a_files_menu_shows_the_project_folder_and_one_word_says_it_does` holds the row that took its place
cut: desktop/crates/panes/src/compact.rs | /// The session's state in a word, for the right of the top row. Idle says nothing. | the word moved the name off the middle; `compact/top.rs` draws the row, and the dot carries the state
cut: none desktop/crates/ui/src/menu/context.rs
cut: none crates/console/src/menu.rs
cut: none desktop/crates/panes/src/files/pane.rs
cut: none desktop/crates/ui/src/code/view/tests.rs
decision: a file is typed into where it is shown with no Edit button: a tap begins at the letter under the finger, a drag scrolls, and what can be done to a file is a row of the one menu every app opens, never a button or a line of words on its screen | the owner, 25 December, holding the phone: "i shouldn't need to press edit button to edit, edit should start if i start typing" and "too much text should be hidden behind action menu or cut" | reversible via the Edit button's row in `code_view::head` and the foot line in Files, Changes and Code
ledger+: desktop app | a file's screen is one row over the text: the way to its place in the file tree, its whole path, find and a menu whose rows are generic words shared by every app (Find, History, Changes, Outline, Problems, Go to symbol, Project folder, Restart, Copy path); a tap begins typing, back from the tree or from Search returns to the file at its place, and only what is wrong has words of its own (`phone_file::a_path_of_sixty_letters_is_whole_on_the_screen`, `phone_file::the_tree_opens_on_the_file_and_back_returns_to_its_place_and_words`, `code_view::edit::tests::a_tap_begins_typing_at_the_letter_under_the_finger`, T0)
ledger+: console editor and viewers | a file's menu has the rows the Mac and the phone have, by the same words, Find and Copy path among them (`menu::tests::a_files_menu_has_the_words_the_other_apps_have`, T0)
---

A file on the phone has one row over it: its whole path, find, and a menu of three dots. The
words that stood there, and the line under the file that said whose copy it is, are gone. History,
Changes, Outline, Problems, Go to symbol, Project folder, Restart and Copy path are rows of the
menu every app shares. A tap on the text begins typing at the letter under the finger, so there is
no Edit button, and a keyboard attached to an iPad types straight in. The chat's name stands in the
middle of the screen with its state's dot before it.

The first sign of the row opens the files list with the file found and in view, and back returns to
the file at the lines the reader left, with the words that were not saved. Back from a file opened
over another one, by the list or from its text, is the file before it at its lines, and then the
place that one was opened from. A file is one step however often it was opened. Every file a pane
shows, on the Mac too, comes up at the lines it was last read at.

Find opens from the row, in a file that is only read too. It says which match of how many, keeps
the match over the keyboard, and "All files" takes the same words and switches to the search panel.
The match in view has the text's two colours the other way round, so it is read in every theme, on
the Mac too. When the find opens or closes the text is at rest in one frame, and a file with no
caret does not follow the keyboard on its way down, so a tap at once lands in the line under it.

A finger that drags over the text selects nothing and opens nothing where it lifts, in a file that
fits the screen too, and a file shows the empty line after its last line end before typing begins,
so no line comes or goes with the first tap. Letters that arrive with a tap, even before the finger
has lifted, go in where the tap lands. With no tap they go in where the caret was, or in the lines
in view of a file nobody typed into.

The terminal's menu of a file has the same rows by the same words. The Mac loses the line at the foot
of Files, Changes and Code, the Restart button and the clock over a file, and has the three dots.
A menu is never wider than the window, so large text on a phone does not cut it.
