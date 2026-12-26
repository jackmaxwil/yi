---
issue: Closes #3194
growth: +3044 one type for the rules of an unsaved text on both ends (`yi_types::draft::Buffer`: splices, answers that never came, a file that changed under it, what crosses), the host's store of it with the agent's notice, the console's bar, compare and paste, and the wire; weighed for deletion: the console's own save (deleted, with its tests), an operational-transform or CRDT merge (refused: one person types on several screens, so whole lines are kept and the last wins), a store in each app (refused: the phone could not carry on from the Mac), and the conflict screen, which waits for its own change; and undo that takes back only one's own words, some 400 lines of code in the three apps: neither editor lets its steps be moved, so the console's are read by walking undo and typed again (`console::steps`) and the Mac's and phone's read and written as the editor's own JSON (`code_view::edit::steps`), round one mover (`yi_types::steps`), which also keeps cursor, selection and scroll on their letters; telling several changes in one write apart was weighed for deletion and kept, as an agent editing above and below one's words is the common case
raise: crate acp +181
raise: crate console +1508
raise: crate runtime +403
raise: crate tools +24
raise: crate types +929
raise: comments +107
raise: tests +2863
cut: crates/console/src/app/editor.rs |     fn save(&mut self) -> Result<String, String> { | the host writes the file, and only while it is still the one the words began from; the console's own write could overwrite a changed one
cut: crates/console/src/app/editor.rs |     fn check_disk(&mut self) -> Result<bool, String> { | the host watches the file and tells every app, where the console asked the disk itself
cut: crates/console/src/editor_view.rs |             "file changed on disk · r reload · k keep", | the bar now offers Compare, Keep mine and the file's own text
cut: crates/console/tests/drive.rs | fn dirty_editor_shows_reload_bar_and_r_reloads() -> TestResult { | the reload bar is gone; `console_editor` runs the bar that took its place through the binary
cut: crates/console/tests/drive.rs | fn agent_edit_reloads_clean_editor_silently() -> TestResult { | the host's notice reloads it now, tested in `console_editor`
cut: crates/console/tests/editor_save.rs | fn a_save_after_a_reload_keeps_the_endings_the_agent_wrote() -> TestResult { | the console no longer writes files; the host's write is tested in `crates/runtime/tests/draft.rs`
cut: crates/tui/tests/streaming.rs | fn next(state: &mut u64) -> u64 { | four tests share one number generator now, `crates/types/tests/support/dice.rs`
cut: none crates/console/src/app.rs
cut: none crates/console/src/app/mouse.rs
cut: none crates/console/src/lib.rs
cut: none crates/console/tests/editor_view.rs
cut: none desktop/crates/panes/src/code_view/pane.rs
shares: #3197 each adds one scene to the list of window sizes, on different lines
shares: #3141 its draft of 2026-12-21 also edits the lists of modules, tools, fields and tests both add to, and the file pane; each change here is a few lines in them, and the languages stage stacks on this one
shares: #2823 both add one module line to the list of cli tests
shares: #3247 it adds chat tools to the console, a few lines each in the files both add keys, modules, tests and design rows to; both sides are kept when the second lands
shares: #3218 it renames one test in the list of tests that run alone; this one adds others beside it
decision: a person's unsaved text of a file is held by the host, one draft a file in `~/.yi/drafts`, and every app shows and edits that one draft; a save writes only over the file the words began from, and never over one that changed since | the owner, 2026-12-23, of the approved screens: "Approve, start building", and "yi tui desktop and ios mobile must have parity"; words kept in one app die with it and cannot be carried to the next | delete `_yi/draft`, `runtime/src/draft.rs` and `~/.yi/drafts`, and give the console its own write back from this change's parent
ledger+: console editor and viewers | what is typed is kept by the host as it is typed and opens again after a crash or in another app, a file that changed meanwhile is never overwritten but offers Compare, Keep mine or its own text, a paste goes into the file, and undo takes back only what was typed in that app (`console_editor::a_file_changed_while_typing_is_compared_kept_and_saved_through_the_binary`, `console_editor::undo_takes_back_only_what_was_typed_in_this_app`, `console_editor::a_paste_goes_into_the_file`, `console_editor::words_typed_in_a_deleted_file_open_again`, T2)
ledger~: console editor and viewers | a reload takes the fresh file's endings, and a typed empty file ends on a newline | a reload takes the fresh file's endings, and a typed empty file is written as it was typed
ledger+: desktop app | a file is typed into where it is shown, on the Mac, iPhone and iPad, with find, undo and Save, and its unsaved words are the host's one draft (`_yi/draft`), so another app carries on from them, and undo leaves the other app's words (`code_view::edit::tests::undo_takes_back_only_what_was_typed_here`, `code_view::edit::tests::a_press_begins_typing_there_and_save_writes_the_file`, `code_view::edit::tests::words_kept_from_another_app_show_at_once`, `code_view::edit::tests::a_comparison_shows_the_file_as_it_is_now`, T0)
---
Files can be edited and saved in all three apps. On the Mac a press in the open file begins
typing there; on iPhone and iPad the Edit button does, with a row of code keys over the
keyboard. What is typed reaches the host within half a second and is kept there, so a crash,
a quit or a dead battery costs at most that much, and the next app to open the file carries on
from the same words. Save writes the file only while it is still the one the words were typed
on. If Yi or anything else changed it meanwhile, nothing is overwritten: a bar says so and
offers Compare, Keep mine, or the file's own text. In the command box Save and Find say "No file is open", and Save "Nothing here is
unsaved", when that is so. An agent that edits a file with unsaved
words in it is told they are there. Undo takes back only what was typed in that app: a line
another app or Yi put in stays, before, after or among one's own words, and undo and redo land
on the right letters past it. A Replace All, a pasted block or the file's own text taken over
one's words goes back in one press, and the lines between that it left alone are not touched.
Words that another app changed too are left as they are now, and the bar says "Undo skips some of
your edits". The cursor, the selection and the lines on screen stay
where they are. A draft nobody touched for 30 days is removed. A save
writes exactly the text on screen, with no final newline added. A chat in its own checkout
saves into that checkout. With no connection the words are on that screen alone, and it says so:
quitting, picking another host or unpairing then asks once and goes on the second press.
