---
version: 0.1615.0
decisions: D942
issue: Closes #3206
growth: +4261 the merge of two sides over what both began from, kept with the draft and re-merged when a file moves again with its answers carried; the trunk brought into a chat's branch in git's object store, with nothing written until its end; and one model of the screen that the terminal, Mac and phone all draw (`yi_types::settle_screen`); weighed for deletion: the apps' two-text comparison (deleted, with its console page), a second merge screen for git's clashes (refused: both causes settle as drafts), a merge routine of our own (refused: git's diff finds the hunks and a test holds the result equal to `git merge-file`), and a merge crate (refused: git is already there); joining search and the timeline added 175 of these: one edit at a time in the pieces of a clashing file, and one record of a finished merge, so that no open turn is named for it (weighed: a record for every file it wrote, refused as git lists the commit already)
shares: #3247 the console draws the settle screen beside the panes that change adds; each adds its own rows to the same lists
shares: #3141 its language server joins the host's lists beside this one, and the languages stage after this already holds it
shares: #2823 both add one module line to the list of cli tests
cut: none crates/acp/src/search.rs
cut: none crates/runtime/src/draft.rs
cut: none crates/runtime/src/draft/edits.rs
cut: crates/runtime/src/environment/merge.rs |                     "The merge stopped on a conflict in {}; {} is left as git left it.", | a merge that would clash is refused before anything is written
cut: desktop/crates/sources/src/git/merge.rs |         "The merge stopped on a conflict in {names}; {home} is left as git left it." | the Mac asks the host to merge, which looks for clashes first
cut: desktop/crates/phone/src/start/far.rs |                 SourceCmd::Run(run) if run.command == MERGE_COMMAND => { | the phone's merge is a request of the model like the Mac's, and the host says what it would take
cut: desktop/crates/sources/src/git.rs |             Ok(SourceCmd::Run(run)) if run.command == MERGE => { | the host merges and says what a merge would take
cut: none crates/runtime/src/environment/merge.rs
cut: none desktop/crates/panes/src/changes/pane.rs
cut: none desktop/crates/panes/src/changes/pane/merge.rs
cut: none desktop/crates/panes/src/changes/pane/tests.rs
cut: none desktop/crates/phone/src/start/far.rs
cut: none desktop/crates/phone/src/start/far/tests/direct.rs
cut: none desktop/crates/sources/src/git.rs
cut: none desktop/crates/sources/src/git/merge.rs
cut: none crates/runtime/src/lane/stage.rs
cut: none crates/acp/src/lib.rs
cut: none desktop/crates/core/src/reduce/step.rs
raise: comments +169
raise: crate acp +117
raise: crate console +855
raise: crate runtime +1868
raise: crate tools +27
raise: crate types +1427
raise: tests +3965
cut: crates/console/src/draft.rs | pub(crate) fn clash_patch(&self) -> Option<String> { | a clash is settled one at a time with both sides and the result in view, so the whole-file compare is gone
cut: crates/console/src/editor_view.rs | fn compared(editor: &mut Editor, inner: Rect, theme: &Theme) -> Option<Compared> { | a clash is settled one at a time with both sides and the result in view, so the whole-file compare is gone
cut: desktop/crates/panes/src/code_view/bars.rs | pub(super) fn compare(pane: &PaneCx<'_>, key: &str, wide: Option<f32>) -> Option<El> { | a clash is settled one at a time with both sides and the result in view, so the whole-file compare is gone
cut: desktop/crates/panes/src/code_view/edit.rs | pub(super) compare: Option<usize>, | the pane holds the clash being settled, not a row of a whole-file compare
cut: desktop/crates/panes/src/code_view/edit/scenes.rs | scene("code/compare", |hub| { | the scenes of settling show each clash where the compare was
cut: desktop/crates/panes/src/code_view/edit/tests.rs | assert!(desk.rect("code-0.both").is_some()); | the compare it pressed is gone; `edit/tests/settle.rs` tests what took its place
cut: crates/cli/tests/console_editor.rs | rows[3].ends_with("− is the file's, + is yours."), | the screen that settles a clash names each side over its own lines
cut: none crates/acp/src/draft.rs
cut: none crates/console/src/app/draft.rs
cut: none desktop/crates/core/src/reduce/drafts.rs
cut: none desktop/tests/journeys/daily/run.py
cut: none scripts/guardrails/baselines/schemas.lock
cut: none crates/acp/src/daemon/blank.rs
cut: none crates/acp/src/history.rs
cut: none crates/cli/tests/draft_wire.rs
cut: none crates/runtime/src/timeline/events.rs
decision: merges resolve in the session's copy, and a clash never leaves the project folder half merged: a merge that would clash is refused before anything is written, no clock ends one that writes files, one git at a time writes a folder, a person can stop it, and what one that ended early left is named with a command that takes out only that, main is merged in git's object store, each clashing file is settled as a draft, and the session's branch takes the result in one fast-forward | plan section 4.7, approved by the owner 2026-12-23; `git merge` in the project folder left its markers there for a person to find | delete `_yi/settle` and `_yi/bring` with `runtime/src/draft/`, and give the changed-file bar its two-text comparison back
ledger+: console editor and viewers | clashes of a changed file are settled one at a time with `1`, `2`, `3`, `4` for neither, or typed words over a result that shows what gets saved, and main is brought into a chat from the review, file by file (`console_editor::settle::clashes_are_settled_one_at_a_time_and_then_saved`, `console_editor::settle::main_is_brought_in_from_the_review_file_by_file`, T2)
ledger+: desktop app | on the Mac, iPhone and iPad a file that clashes is settled a clash at a time with both sides and the result in view, and main is brought into a chat's own copy from Changes (`code_view::edit::tests::settle`, `changes::pane::tests::bring`, T0)
---
When a file changed on disk under words you typed, or main and a chat changed the same lines, one screen settles it. It shows the clashes one at a time: your text, the other text, and the result that will be saved. Take yours, theirs, both or neither, or type your own. Changes to other lines are already in, and the screen says which.

The chat's Changes offers main once it has moved on. A clean one comes in on one press. Files that clash are listed there and settled in the same screen, and nothing in the chat's copy changes until you press Bring main in. Stop leaves everything as it was. A file renamed on both sides, or a file on one side and a folder on the other, cannot be settled here: Yi says so before it begins. It needs git 2.38 on the computer Yi runs on; with an older one, every app says that in place of the offer, and what to do.

A merge into the project folder that would clash is now refused before anything is touched. It used to stop half way and leave conflict marks in your files. A slow merge is waited for, however long it takes, and one press of Stop ends one that hangs, in every app. If git had written some files by then, Yi names them and gives a command that takes out only those; your own files stay. A second press while a merge runs is told so and does nothing. A merge of your own under way there is left alone, and a file git ignores is never written over: Yi names it and asks you to move it first.

Replace works in a file you are settling, and leaves out a match inside a clash that is still open, saying how many it left. Two replaces or a merge in one folder wait a few seconds for each other, and one that still cannot run says what is there. Words another app typed into an answer are shown before a press can replace them. A file's timeline opens over its clashes without losing an answer, and an older version goes back only once they are settled. Main brought in is one commit in each file's timeline.

Ask Yi puts the three texts of the clash in the chat for you to send, unless words, or an old message you are editing, wait there. Its answer is advice: it settles nothing by itself.
