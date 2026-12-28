---
version: 0.1633.0
decisions: D962
issue: Closes #3204
shares: #3141 it adds language help to a chat, and this adds commits, with Yi's own gits kept from what an agent may write; each adds its own arm in the same lists
growth: +8043 the uncommitted work as files and pieces (`yi_types::commit`, with the ticks every app shares), the commit from an index of its own with its gate against a commit made meanwhile (`runtime/src/commit`), the push, the drafted message, the review's new scope, what puts a folder right after a Yi that was killed mid-commit, and about 520 lines of code for what two Yis tell each other of the git settings they write (without them each refused every look, commit and merge of the other for good; a push that leaves out what its branch follows while another Yi is open was weighed, and would not have helped a lane added or a branch dropped); weighed for deletion: a commit written in each app (refused: three copies of the one thing that must never take the wrong line), `git add -p` driven through its prompts (refused: it stages in the person's own index and cannot be undone when a hook refuses), and the console's put back of a branch hunk, which now has one verb for both
raise: crate acp +219
raise: crate console +2784
raise: crate permission +2
raise: crate runtime +3854
raise: crate tools +464
raise: crate types +723
raise: comments +502
raise: tests +6471
cut: none crates/console/src/app/diffs.rs
cut: none crates/console/src/panes.rs
cut: none crates/console/src/render.rs
cut: none crates/runtime/src/lane/hostgit.rs
cut: none crates/runtime/src/lane/land.rs
cut: none crates/runtime/src/lane/mod.rs
cut: none crates/runtime/src/lane/remote.rs
cut: none crates/runtime/src/plan/why.rs
cut: none crates/tools/src/lib.rs
cut: none crates/tools/src/process.rs
cut: none crates/tools/src/sandbox/seal.rs
cut: none crates/types/tests/acp_methods.rs
cut: none desktop/crates/panes/src/changes/pane.rs
cut: none desktop/crates/panes/src/changes/pane/lines.rs
cut: none docs/YI_DESIGN.md
cut: none crates/console/src/app/records.rs
cut: none crates/console/src/app/review.rs
cut: desktop/crates/panes/src/code_view/edit/tests.rs | assert_eq!(steps.0 + steps.1, left.0 + left.1 + lost, "round {round}"); | a step of two carets may lose one place and keep the other, so more may be said than is gone
cut: none crates/types/src/draft.rs
cut: none crates/types/src/steps.rs
cut: none desktop/crates/app/src/shell/view/scenes.rs
cut: none crates/console/src/app/past.rs
cut: none crates/tools/src/objects.rs
cut: none crates/acp/src/lib.rs
cut: none crates/runtime/src/draft/bring.rs
cut: none crates/runtime/src/timeline.rs
cut: none crates/runtime/src/lane/hostgit/writes.rs
cut: none desktop/crates/core/src/reduce/step.rs
cut: none desktop/crates/panes/src/changes/pane/tests.rs
cut: none desktop/tests/journeys/daily/run.py
cut: crates/runtime/src/environment/merge.rs | let range = format!("{base}..{branch}"); | a merge takes the one commit it looked at, by its id, since one made meanwhile came in by the name of the branch and wrote over an ignored file
cut: crates/runtime/src/environment/merge.rs | let held = (!asked.dry).then_some(held); | a look no longer takes the folder even for a moment, since that refused a commit pressed just then; it only reads what has it
cut: crates/tools/tests/contain.rs | std::fs::write(&config, "the host's\n")?; | a config written while a git of the host's ran was taken for the host's own, and named a hook of the next commit; it is put back now
cut: crates/console/src/app/draft/settle.rs | (true, true) => bring.due = Some(BringAsk::Abandon), | a second press of the same key was the yes, and a key held down gave it by itself; `y` answers now
cut: crates/console/src/app/show.rs | diff.bring.armed &= typed == Some(KeyCode::Char('B')); | a second press of the same key was the yes, and a key held down gave it by itself; `y` answers now
cut: crates/console/tests/drive.rs | fn landing_from_review_asks_for_a_second_press() -> TestResult { | a second press of the same key was the yes, and a key held down gave it by itself; `y` answers now
cut: crates/cli/tests/console_editor/settle.rs | desk.play("type BB")?; | a second press of the same key was the yes, and a key held down gave it by itself; `y` answers now
decision: a person's commit is made by the host from the pieces they ticked, in an index of its own, with the repository's hooks and signing as if typed by hand, and only the committed paths are reset in the real index; it never forces a push, and a push to the main branch is asked about first, by its name | the owner, 2026-12-23, of the approved screens: "Approve, start building"; committing from each app's own git would be written three times, and could take what an agent or another terminal had staged | delete `_yi/changes`, `_yi/commit`, `_yi/push` and `runtime/src/commit.rs`, and commit from a terminal
ledger+: console editor and viewers | a review opens on the folder's uncommitted work, where space ticks a piece, `e` writes the message, `d` has Yi draft it, `c` commits, `p` commits and pushes and `u` puts a piece back, with a running hook's words and its Stop on show; `l`, `B`, `0`, `u` and a `p` to the main branch ask on screen and `y` answers, a held key never does (`drive::landing_from_review_asks_for_a_yes`, T0; `commit_console::the_keys_alone_commit_a_ticked_piece_and_push_it`, T2)
ledger+: desktop app | Changes opens on the folder's uncommitted work with a box on every file and piece, the message under it typed or drafted by Yi, Commit and Commit and push, a running hook's words and its Stop, and Put back by piece, asked first; a phone ticks the same rows and commits from a sheet that stays up on a refusal (`a_phone_commits_one_piece_of_two_past_a_hook_that_first_refuses`, `tests/journeys/daily/fixtures/commit.json`, T2)
---
Chosen pieces of the uncommitted work can be committed from a review: whole files or single
pieces are ticked, the message is typed or drafted by Yi, and the commit takes what is ticked and
nothing else, whatever an agent or another terminal has staged meanwhile. The repository's hooks
run and its commits are signed as if typed by hand; what a hook prints shows as it runs, and it is
stopped by the person, never by a clock. A file Yi is editing right now says so and waits
unticked. A push never forces, says where it goes, and to the main branch, or to any
where the remote does not say which that is, asks first, by its name.

In the terminal's review, what cannot be taken back is asked about on screen and answered by `y`: `l`
to land, `B` to stop bringing main in, `0` to start a clash over, `u` to put a piece back, `p` to
push to the main branch. It was a second press of the same key, which a key held down gave by itself.
Any other key, a paste or a click takes the question back. When the commit is made and only its push
still asks, `p` answers. A key that needs the host is refused while nothing is connected, and an
answer the connection took is said.

The Mac and phone apps do the same from Changes, with what is ticked, typed and running kept once
a session, so every view of it agrees. Work left out of one commit stays out of the next until the
folder is clean, and does not keep the commit made from being pushed.

A Yi that is killed mid-commit leaves nothing for a person to clear up: the next look at the
folder finishes what git had done and drops the rest. A commit that would leave a conflict's
markers in, or land on another branch than the one shown, is refused in words, and so is a push to
a bare address, with the git command that does it. A branch made from another one is pushed under
its own name, which is shown before the press. A tick, whole or part, that takes the place of other staged text
says so, and so does a folder whose git settings Yi put back, for as long as the changed ones are
kept. Settings changed in the same folder just before a press stop it, and the next press goes
through; those changed in another person's folder leave it alone. A hook in a folder that git ignores
runs like any other, and the list says that a change to it does not show.

A stopped commit first asks its hook to end as Ctrl-C does and gives it up to 15 seconds, saying so,
since a hook such as `pre-commit` keeps the unticked work aside while it runs. Work that a stopped or
failed commit's hooks still took away is named, with the command that brings back that and nothing else. A commit goes
only to the branch it was begun on. Putting back a file removed or renamed with git clears its staged
removal too. What a file held is stored before a piece of it goes back, is in its timeline, and where
it cannot be stored nothing is put back. A file whose change cannot be read is one
row that says so, and no longer takes the others off the list. Files named as people name their key
files are never shown to the model that drafts a message.

One commit, push, put back, replace or merge runs in a folder at a time, whichever app or Yi began
it: the others wait a few seconds, saying what for, and one that still cannot run says what is there
and writes nothing. Bringing main in is offered over the
uncommitted files too. A commit made here is in each file's timeline as the person's, and an open
timeline is read again when one ends. A Save that lands as a piece goes back is kept, what is merged
is the very commit that was checked, and a merge first clears what a killed commit left.

Where all the words an editor deleted come back at their place, as with a piece put back, undo does
not put them in again, and says that it skips them. For anything else that came in there, and where
the text it replaced held those words already, undo still brings the deleted words back, beside it.
A deletion with an empty line in it, or from two carets, no longer stops undo there.
A line put in beside one like it is followed as what it is. On a phone the branch's files and commits are
read again once the work moves or the branch is picked, and a clashing file opens in front of the
list. Bringing main in is not offered while main holds the same files. In the terminal the review's
key works from an open file too, for a chat on screen first and then the one with the nearest
folder around it, and goes to that chat's review if it is open already. A save that one chat refuses
goes next to another chat on screen, then to one of another folder.

Two Yis open on one repository no longer undo each other's git settings. What a pushed branch
follows, a dropped or renamed branch, `yi bind`, a remote that `yi host` adds and origin's `HEAD` are
written by Yi itself in one place, under git's own lock, from the text it compared; a git of Yi's that
would write them is refused. Each write, and each worktree added, is noted first under `~/.yi/seals`,
where no walled command and no file tool reaches. Another Yi follows from the text it sealed itself to
the last one noted and nowhere else. A program run in NoClip or Yolo has no box and can write a note, as
it can write the settings.
"Put these lines back" on a line's menu asks under that line's piece among the uncommitted files.
