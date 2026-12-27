---
issue: Closes #3220
growth: +286 the words the terminal's menu of a file shares with the apps, Changes and the answers of a question for a file, the chat a file was opened from, read before the editor takes the keys, and what a run that did not build says at its tests; weighed for deletion: the rows about the line the cursor is on stay, since the terminal has no right click on a word
raise: comments +4, crate console +223, crate types +63
raise: tests +327
shares: #3247 it adds tools to the console and changes files of it this branch changes too; whichever lands second keeps both sides
shares: #3272 it adds rows that move a project to the shared menu, and this gives a file's menu rows and a handler of its own; four small conflicts beside those of the stages below, in by_kind.rs, acts.rs, menu/context.rs and the rows gate, are for whichever lands second, where both sides stay and the file rows are the ones here
shares: #3263 it draws the task list as a table; they meet in the lists of scenes and in different paragraphs of the desktop's design
shares: #3141 its draft of 2026-12-21 also edits the lists of commands, the windows' roots and the file and Changes panes; each change here is a few lines in them, and the languages stage takes that draft in
cut: desktop/crates/core/src/command/by_kind.rs |                     plain(FILE_CHANGES, "What this thread changed in it", Icon::Diff), | the same row is now the one word Changes, and the rows nothing carried out are gone from a file's menu
cut: desktop/crates/panes/src/files/pane/copy.rs | //! The line over a thread's files that says which copy of the project they are. | the owner does not want the line; the menu's Project folder row, checked while it is shown, does its work
cut: desktop/crates/panes/src/files/pane/tests.rs | fn panes_on_the_agents_checkout_say_so_and_can_show_the_project_folder() | the foot it tested is gone; `a_files_menu_shows_the_project_folder_and_one_word_says_it_does` holds the row that took its place
cut: desktop/crates/panes/src/compact.rs | /// The session's state in a word, for the right of the top row. Idle says nothing. | the word moved the name off the middle; `compact/top.rs` draws the row, and the dot carries the state
cut: desktop/crates/panes/tests/support/rows.rs | pub const DEBUGGER: [&str; 8] = [ | the debugger on the host carries out the buttons this list excused, so it is gone from the rows gate
cut: desktop/crates/app/src/shell/view/tests/rows.rs |     debugger: &[&walk::DEBUGGER], | that list is gone
cut: desktop/crates/phone/src/root/tests/rows.rs |     debugger: &[ | that list is gone, and the phone's debugger runs on the host
cut: desktop/crates/panes/src/compact/up.rs | pub fn over(win: &mut Win, tx: &mut Tx, open: impl FnOnce(&mut Win, &mut Tx)) { | every page opened from another has that one as its back now, `narrow::under`, so no caller asks for it
cut: desktop/crates/panes/src/code_view/pane.rs | /// The path of the open file (record 4.3), its name in bright; at the right how safe its unsaved | the row over a file is drawn by `code_view/head.rs`, with the whole path and the menu
cut: desktop/crates/panes/src/code_view/edit/tests.rs | fn a_touch_screen_begins_with_edit_and_has_its_own_keys() -> Check { | the Edit button is gone; `a_tap_begins_typing_at_the_letter_under_the_finger` holds what took its place
cut: desktop/crates/panes/src/code_view/bars.rs |             button(tokens, Button::Plain, "Edit", None) | typing begins with a tap or a letter, so the Edit button is gone
cut: desktop/crates/panes/src/code_view/past.rs | pub(super) fn opens(pane: &PaneCx<'_>, key: &str) -> Option<El> { | the clock over a file is gone; History in the file's menu opens the timeline and closes it, and `named` is `menu/file.rs`'s
cut: desktop/crates/ui/src/menu/context/tests.rs | fn is_it_safe_is_asked_only_of_a_file_a_change_or_a_command() -> Check { | a file's menu asks nothing now; `is_it_safe_is_asked_only_of_a_change_or_a_command` holds the rest
cut: crates/console/src/app/draft.rs |     pub(super) fn draft_session(&self, path: &str, tried: &[SessionId]) -> Option<SessionId> { | it takes the chat the file was opened from first
cut: desktop/crates/app/src/shell/view/tests/beside.rs |     let key = format!("code-{}.breadcrumb", pane.0); | the row over a file says its whole path as one label, so the test reads that and pieces no words together
cut: desktop/crates/panes/src/changes/pane.rs |     crate::files::pane::copy::under(pane, &key, body) | the line under the files that said whose copy they are is gone
cut: desktop/crates/panes/src/code_view/edit.rs | /// A press on the code: typing begins there. A finger that reads does not raise the keyboard, so | a tap begins typing now, which `begin.rs` holds, and `place.rs` keeps the lines a file was read at
cut: desktop/crates/panes/src/code_view/help/tests/meanwhile.rs | fn a_finger_restarts_the_server_beside_its_state() -> Check { | Restart is a row of the file's menu; `a_server_that_fails_marks_the_menu_and_moves_no_line` holds it
cut: desktop/crates/panes/src/code_view/help/tests/reading.rs | fn a_phone_says_unsaved_in_full_beside_a_server() -> Check { | neither stands over a file now; `a_phones_row_has_only_the_path_and_save` holds the row
cut: desktop/crates/panes/src/code_view/help/view.rs |     // What is slow to start or has no answer says so here; a server that is not there says why | a server that failed says why in the menu, and Rename is a button that waits for a name
cut: desktop/crates/panes/src/code_view/pane/tests.rs | fn a_language_server_that_is_not_running_says_why_beside_the_path() -> Check { | it says why under Restart in the menu, which `a_server_that_fails_marks_the_menu_and_moves_no_line` holds
cut: desktop/crates/panes/src/code_view/settle.rs | /// The right of the row over the clashes: how many are settled, Ask Yi and Save. | the words and the buttons come apart now, for the row `head.rs` draws, whose Save this is too
cut: desktop/crates/panes/src/lsp/marks/surface.rs | /// The server that reads the file at `path`, as its row's dot and name (record 6.4.2); none | the server's name, dot and Restart left the row over a file for its menu
cut: desktop/crates/panes/src/testing/pane.rs |                 true => compact::show(win, tx, PaneKind::Debugger), | the debugger opens as every page over another does, with this one as its back
cut: none crates/console/src/app/menu.rs
cut: none desktop/crates/panes/src/code_view/refs.rs
cut: none desktop/crates/ui/src/code/view.rs
cut: none desktop/docs/architecture.md
cut: none desktop/crates/panes/src/code_view/edit/scenes.rs
cut: none desktop/crates/ui/src/grid_view/view.rs
cut: none desktop/crates/ui/src/menu/context.rs
cut: none desktop/crates/app/src/shell/view/scenes.rs
cut: none crates/console/src/menu.rs
cut: none desktop/crates/panes/src/files/pane.rs
cut: none desktop/crates/ui/src/code/view/tests.rs
decision: a file is typed into where it is shown with no Edit button: a tap begins at the letter under the finger, a drag scrolls, and what can be done to a file is a row of the one menu every app opens, never a button or a line of words on its screen | the owner, 25 December, holding the phone: "i shouldn't need to press edit button to edit, edit should start if i start typing" and "too much text should be hidden behind action menu or cut" | reversible via the Edit button's row in `code_view::head` and the foot line in Files, Changes and Code
ledger+: desktop app | a file's screen is one row over the text: the way to its place in the file tree, its whole path, find and a menu whose rows are generic words shared by every app (Find, History, Changes, Outline, Problems, Go to symbol, Project folder, Restart, Copy path); a tap begins typing, back from the tree or from Search returns to the file at its place, and only what is wrong has words of its own (`phone_file::a_path_of_sixty_letters_is_whole_on_the_screen`, `phone_file::the_tree_opens_on_the_file_and_back_returns_to_its_place_and_words`, `code_view::edit::tests::a_tap_begins_typing_at_the_letter_under_the_finger`, T0)
ledger+: console editor and viewers | a file's menu calls the rows it shares with the Mac and the phone by the same words, Find and Copy path among them, and every row in it does something (`menu::tests::a_files_menu_has_the_words_the_other_apps_have`, `console_code::every_row_of_a_files_menu_does_what_it_says`, T2)
---

A file on the phone has one row over it: its whole path, find, and a menu of three dots. The
words that stood there, and the line under the file that said whose copy it is, are gone. History,
Changes, Outline, Problems, Go to symbol, Project folder, Restart and Copy path are rows of the
menu every app shares. A tap on the text begins typing at the letter under the finger, so there is
no Edit button, and a letter typed with nothing focused begins typing too, on an iPad's keyboard and
on the Mac, unless a menu or a list stands over the file. The chat's name stands in the
middle of the screen with its state's dot before it.

The first sign of the row opens the files list with the file found and in view, and back returns to
the file at the lines the reader left, with the words that were not saved. Back from a file opened
over another one, by the list or from its text, is the file before it at its lines, and then the
place that one was opened from. A page is such a step too: the debugger opened from a file, from the
page of tests or by a command over either goes back to it. A page a command opens over the list of
chats has no such step, nor the page in front when a wide iPad's window turns narrow. A file is one step however often it was opened, and picking another
chat leaves the steps behind. The answer a file or a trace was opened from is such a place too: back
from it is the chat at the lines that were read. A pane shows each of the last 32 files at the lines it was read at, on
the Mac too, one whose text has to be read again included.

A language server that failed is a mark on the three dots, and why is a line under Restart in the
menu, so nothing stands over the text or moves it. The whole reason is on the Language servers page,
to copy. Every row and button over a file does something or stands dim and says why: Undo with
nothing typed since the file opened, Rename with no name yet, Save with a clash left to settle. The
question whether a folder's code may run is one line with its answers.

Find opens from the row, in a file that is only read too. It says which match of how many, keeps
the match over the keyboard, and "All files" takes the same words and switches to the search panel.
A file found there is named by its whole path, over as many lines as that takes.
The match in view has the text's two colours the other way round, so it is read in every theme, on
the Mac too. When the find opens or closes the text is at rest in one frame, and a file with no
caret does not follow the keyboard on its way down, so a tap at once lands in the line under it.

A finger that drags over the text selects nothing and opens nothing where it lifts, in a file that
fits the screen too, and a file shows the empty line after its last line end before typing begins,
so no line comes or goes with the first tap. Letters that arrive with a tap, even before the finger
has lifted, go in where the tap lands. With no tap they go in where the caret was, or in the lines
in view of a file nobody typed into. A key that is no letter comes after the letters that wait, a
tap before the host has read the file types once it has, unless the person has gone to another field
by then, and letters never go into another file. A press in the empty room under the last line types
at the end of the file. While a file's menu or a phone's list of chats is open, letters go nowhere
until it is closed; a tap on the file closes it and types. On the Mac and a wide iPad a list that
has the keyboard keeps a letter for itself: a press on a file's row in Files leaves the keyboard in
the list, so the arrows go on there, until the text or its tab is pressed.
A letter goes into a file only when the file is what was pressed or stepped to last: a press on
anything else, or the keyboard going anywhere else, ends that until the file is pressed again. A
file that was being typed into gives the keyboard up at that press on the Mac, though not when a
line between two panes or the edge of the list of chats is dragged. On an iPad it keeps it, since a
finger there may only scroll.

The terminal's menu of a file calls the rows it shares with the apps by the same words: Find,
History, Changes, Outline, Problems, Go to symbol, Restart and Copy path. It has no Attach
and no Project folder, and keeps eight rows about the line the cursor is on. Changes there opens the
changes of the session the file is read through, and is left out without one: of two chats in one
folder, the one the file was opened from, or the one whose agent showed it. In the
debugger, keys pressed right after enter on "shows more frames" move nothing until the
list is drawn, so they no longer take off a breakpoint that was never seen picked. The Mac loses the line at the foot
of Files, Changes and Code, the Restart button and the clock over a file, and has the three dots. A
menu is never wider than the window, so large text on a phone does not cut it. Changes there finds a
file that only the chat's own edits list, as once it is committed.

The arrow beside a test is queued as soon as it is pressed. When the tests did not build, the test
pressed has the sign of one that failed, and a line over the file says "The tests did not build" with
a way to the page of tests. After a run that built and ran no test the line says that, and the sign
stays as it was. Both stay until the next run, on the Mac and the iPad too, and the
terminal has the same sign and says why under the file as it did.
