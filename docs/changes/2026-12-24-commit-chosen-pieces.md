---
issue: Closes #3204
growth: +3448 the uncommitted work as files and pieces (`yi_types::commit`, with the ticks every app shares), the commit from an index of its own with its gate against a commit made meanwhile (`runtime/src/commit`), the push, the drafted message, and the review's new scope; weighed for deletion: a commit written in each app (refused: three copies of the one thing that must never take the wrong line), `git add -p` driven through its prompts (refused: it stages in the person's own index and cannot be undone when a hook refuses), and the console's put back of a branch hunk, which now has one verb for both
raise: crate acp +210
raise: crate console +1490
raise: crate runtime +1282
raise: crate tools +28
raise: crate types +448
raise: comments +151
raise: tests +1398
cut: none crates/console/src/panes.rs
cut: none crates/console/src/render.rs
cut: none crates/types/tests/acp_methods.rs
decision: a person's commit is made by the host from the pieces they ticked, in an index of its own, with the repository's hooks and signing as if typed by hand, and only the committed paths are reset in the real index; it never forces a push, and a push to the main branch is asked for twice by its name | the owner, 2026-12-23, of the approved screens: "Approve, start building"; committing from each app's own git would be written three times, and could take what an agent or another terminal had staged | delete `_yi/changes`, `_yi/commit`, `_yi/push` and `runtime/src/commit.rs`, and commit from a terminal
ledger+: console editor and viewers | a review opens on the folder's uncommitted work, where space ticks a piece, `e` writes the message, `d` has Yi draft it, `c` commits, `p` commits and pushes and `u` puts a piece back, with a running hook's words and its Stop on show (`commit_console::the_keys_alone_commit_a_ticked_piece_and_push_it`, T2)
---
Chosen pieces of the uncommitted work can be committed from a review: whole files or single
pieces are ticked, the message is typed or drafted by Yi, and the commit takes what is ticked and
nothing else, whatever an agent or another terminal has staged meanwhile. The repository's hooks
run and its commits are signed as if typed by hand; what a hook prints shows as it runs, and it is
stopped by the person, never by a clock. A file Yi is editing right now says so and waits
unticked. A push never forces, says where it goes, and to the main branch is asked for twice.
