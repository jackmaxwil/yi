---
version: 0.1611.0
decisions: D939
issue: Closes #3205
growth: +3529 the walk of a folder with unsaved words in it, the edit set and its undo, the client the three apps share, the two requests and the terminal's pane; weighed for deletion: `grep/hits.rs` (deleted, one matcher now), a notice after each replace (deleted, the watch on open files already sends it), a second matcher for the apps (refused, the model's `grep` runs the same one), and a delete-the-words replace (not built, an empty field means only find)
raise: crate acp +208
raise: crate console +1470
raise: crate runtime +913
raise: crate tools +61
raise: crate types +877
raise: comments +128
raise: tests +2413
cut: none crates/acp/src/daemon.rs
cut: none crates/console/src/app/chat.rs
cut: none crates/console/src/keys.rs
cut: none crates/tools/src/grep.rs
cut: none crates/console/src/app.rs
cut: crates/runtime/src/draft.rs | file.sync_all().map_err(failed)?; | `yi_tools::overwrite` has flushed the file before it returns, and a second flush doubled the time of a replace in 5,000 files
cut: none desktop/crates/panes/src/code_view/edit.rs
decision: a change to several files is proposed as an edit set, byte ranges in texts named by their hash, and made only when every one of them still hashes the same; a file with unsaved words is changed in the person's draft, and undo is another edit set held to the same checks | the owner's plan for the editor stages names one Edit set that search, rename, quick fix and format all use; a write file by file leaves half a rename behind when the third file has moved | delete `_yi/edits` and `runtime/src/draft/edits.rs`, and have each feature write its own files through the guarded write
shares: #3141 its draft of 2026-12-21 also adds to the lists of modules, tools, requests and tests both add to; each change here is a few lines in them, and the languages stage takes that draft in
shares: #2823 both add one module line to the list of cli tests
shares: #3247 it adds chat tools to the console, a few lines each in the files both add keys, panes, modules and tests to; both sides are kept when the second lands
shares: #3250 both add one module line to the list of runtime modules and one to the list of its tests
ledger=: project search and replace | 17.4, 17.5 | core | H | M | `_yi/search` finds words, whole words or a pattern in the folder a chat works in, unsaved words included, a page at a time; every app ticks lines and files, shows the replacement in place, replaces what is left ticked as one `_yi/edits` set that is written whole or not at all, and undoes it; ticked lines go into the chat (`search_wire::the_terminal_finds_replaces_puts_back_and_adds_to_the_chat`, `search_wire::a_replace_over_another_apps_words_writes_nothing_and_both_apps_hear_of_the_next`, T2)
ledger+: desktop app | ⌘⇧F, or Search in the phone's list of panels, finds words in the session's folder and replaces the lines left ticked, with Undo (`search::pane::tests::typed_words_are_found_left_out_replaced_and_put_back`, `search::pane::tests::a_phone_reads_each_line_before_and_after_and_every_press_fits_a_finger`, T0)
---
A person can search a chat's folder and replace what is found, in all three apps. The terminal opens
Search with ⌥f or its button in the header, the Mac with ⌘⇧F or Find in Folder in the Edit menu, the
phone from its list of panels. Results come as the words are typed, grouped by file, with switches
for case, whole words and patterns, and fields for which files to look in and which to skip. Text
typed into a file and not saved yet is searched as it stands. Every line shows what it would become
before anything is written, and a tick leaves a line or a whole file out. If that file then changes,
it comes back with nothing ticked and reads "changed · tick again". Replace checks every file first:
if one changed since the search, nothing is written and the pane names it. A file with unsaved words
is changed in those words, and the copy on disk waits for the save. If a write fails half way, the
pane says which file it stopped at. Yi does not restart a project's worker while a replace runs. What git
keeps for itself is never changed, nor a file outside the project whose folder a link put in place of
one inside. Undo puts everything back under the same checks; each file that changed since, or can no longer be
written, is named with the reason and stays as it is, and a second Undo puts back the others. In a
file open in the app that replaced it is also a step of that file's own undo; in any other app it
is not. Add to chat
attaches the ticked lines to the next message. The model's own `grep` now shares the walk and the
matcher and answers as before. A search lists 5,000 matches at most, and 5 MiB of matches and
their replacements, and says so when there are more, as it does for files over 2 MiB, files that are not text and lines too long for a pattern. An
older Yi on the other end is named as too old to search.
With no file open, Save and Find in the Mac and phone apps are off and say "No file is open";
Save says "Nothing here is unsaved" when that is so.
