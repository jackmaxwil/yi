---
issue: Closes #2528
cut: none python/yi_sdk/src/yi_sdk/__init__.py
cut: none scripts/pr_review.py
shares: #2524 both edit python/yi_sdk/src/yi_sdk/__init__.py: this branch changes kill_tree, _end and Pipe.close, #2524 adds plan methods to Session and imports at the top; separate regions, whichever lands second merges main
---
`pr_review.py --selfcheck`, which the commit hook and the guardrails lane run, no longer fails under a long TMPDIR, hangs on a loaded machine, or fails when two worktrees run it at once.

The SDK cases compared the two paths' refusal messages as `forge.Unanswered` carries them, which is the last 600 characters of the error. The refusal quotes a diff with the scratch repository's path in it, so a long TMPDIR moved where each path's tail began and cut them at different words ("he run ended on a denied write call"): a failure on every run with the default macOS TMPDIR, and none with a short one. The cases now record each attempt's whole exit code and error line before `ask` cuts them, and compare those, with the same check for the overloaded provider's line.

The hang was in yi-sdk's `Session.kill()` and `Yi.kill()`. They listed the child's processes once, asked it to stop, and killed the groups that listing named; a process started between the listing and the kill, in a group of its own, escaped. It kept the child's pipe open, and the SDK's close then waited on a reader blocked on that pipe: one guardrails run under load spent 603 s in the case that hangs at `initialize`. The kill now stops every group it finds and lists the tree again until a listing finds no new group, then kills them all. A killed session ends its own reads, and the SDK's close leaves a stream a reader thread still blocks on to that daemon thread instead of waiting for it.

The stand-in that hangs now starts its escaping process only when the kill's own ask arrives, so every run meets that race; and the case that hangs at resume waits on its first call's answer (a schema miss) rather than giving it 5 seconds, and times only the call under test.

The selfcheck also took PR 9's round lock in the git dir every worktree shares, so two worktrees' hooks at once failed with "another round is running"; its cases now lock in a directory of their own.
