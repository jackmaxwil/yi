---
version: 0.1613.0
decisions: D940
issue: Closes #3207
growth: +3926 one reader of what is already recorded (which session's step, turn, save or commit changed this file, each credited once), one state the terminal and the desktop app share (`yi_types::past::Past`), the terminal's list beside a diff, and the wire; weighed for deletion: a store of history of its own (refused: a second copy with its own sweep), a watcher of outside edits (refused: comparing with the file now shows them), and a second write path for restore (refused: it is a draft like any other)
raise: crate acp +165
raise: crate console +823
raise: crate runtime +1999
raise: crate tools +295
raise: crate types +608
raise: comments +224
raise: tests +2975
cut: none crates/acp/src/search.rs
cut: none crates/runtime/src/draft.rs
cut: none crates/acp/tests/acp_unit.rs
cut: none crates/runtime/src/fetch/mod.rs
cut: none crates/acp/src/daemon/blank.rs
cut: none crates/acp/src/review.rs
cut: none desktop/crates/phone/tests/journey.rs
cut: crates/tools/src/checkpoint.rs | self.git(&["cat-file", "blob", tree.as_str()]) | content answered by its id alone answers under any path, so a wall on the path judged the wrong one; a save is a tree of its one file instead
cut: none crates/acp/src/draft.rs
cut: none crates/cli/tests/console_editor.rs
cut: none crates/console/src/app/draft.rs
cut: none crates/console/src/app/mouse.rs
cut: none crates/console/src/editor_view.rs
cut: none scripts/guardrails/baselines/schemas.lock
shares: #3250 both add one module line to the runtime's list and one to its list of tests
decision: a file's timeline is read from what Yi already records (step and turn snapshots, commits) and one new record, a person's save, whose content goes into the checkpoint store and leaves with its 30-day sweep; an older version only ever goes back through the file's unsaved draft | the owner, 2026-12-23, of the approved plan: a file's history is one list of what Yi, the person and git did to it, with no second store and no second way to write a file; a store of its own would need its own sweep and could disagree with the snapshots undo uses | delete `_yi/history`, `runtime/src/timeline.rs` and the `file_saved` record; the records already written are read by nothing else
ledger+: console editor and viewers | ⌥h (or `t` on a file in Files) shows everything that changed a file, newest first, over every chat of the project, beside what the picked change did or how it differs from the file now; ↵ puts that version in the editor unsaved, a deleted file included, and ⌥l names the change that wrote a line (`console_timeline::the_built_console_restores_what_a_save_replaced`, T2)
ledger+: desktop app | a file's timeline opens from the clock over the file, the file's menu or the bar that says who wrote a line, on the Mac, iPhone and iPad, and a version goes back as unsaved words that one undo takes out (`code_view::edit::tests::past::a_version_goes_back_as_unsaved_words_and_one_undo_takes_it_out`, `code_view::edit::tests::past::a_phone_shows_the_list_then_the_change_and_goes_back`, `code_view::edit::tests::past::a_deleted_file_is_brought_back_unsaved`, T0)
---
Every file has a timeline in all three apps: what Yi's steps and turns, the person's own saves
and the project's commits did to it, newest first, across every chat of the project and through
renames, whoever made them and committed or not: a commit that renamed the file is a row that says
what it was named before, and a file whose rename cannot be known says its history begins there.
Pick a change to see what it did, or how that version differs from the file now.
Restore puts the version into the editor as unsaved words: it can be read, undone and saved,
and it never overwrites a file that changed meanwhile. A deleted file comes back the same way.
Asking who wrote a line now also answers for lines that are not committed yet, naming the step,
the save or the turn, and for a file git does not hold at all; when the look back stops at a
limit it says so and names the limit. In the desktop apps "Which turn wrote this" on a line of an
open file says it there; anywhere else it still opens the turn that last wrote the file. A row names a chat only when that chat's record names the
file: otherwise it says a turn in this folder changed it. A command that ran while another chat
was at work in the folder says so. Yi keeps old content 30 days, as it does for undo; past that,
past the eighth rename, and wherever steps were not recorded, the list says what is missing. An
agent kept out of a folder can no longer read any snapshot (`checkpoint://`), because a snapshot's
address does not say which folder it was taken in, and could be of the folder it is kept out of. A `checkpoint://` address now spells a
space as `%20`, a percent sign as `%25` and a `#` as `%23`, so every name git holds has one. One
undo in the terminal's editor now takes back a whole replaced text, where it could leave half of
it, and it reaches 1,000 edits back, not 50. The snapshot store is now readable by its owner
alone.
