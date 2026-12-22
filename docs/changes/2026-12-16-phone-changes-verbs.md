---
version: 0.1552.0
issue: Refs #3062
ledger~: desktop app | (`branch_diff::a_revert_puts_back_the_one_hunk_its_lines_name`, `branch_diff::a_checkouts_branch_merges_into_its_project_folder`, `branch_diff::a_worktree_diff_shows_each_untracked_file_as_new`, T0) | (`branch_diff::a_revert_puts_back_the_one_hunk_its_lines_name`, `branch_diff::a_checkouts_branch_merges_into_its_project_folder`, `branch_diff::a_worktree_diff_shows_each_untracked_file_as_new`, `start::far::tests::direct::a_hunk_goes_back_and_a_checkout_merges_by_the_hosts_verbs`, `start::far::tests::direct::an_untracked_file_the_host_sends_as_a_patch_is_a_change_row`, T0)
---
The phone's Changes pane now acts on the host verbs #3110 added. Put back asks
`_yi/revert_hunk` with the file and the hunk's lines as shown, then reads the diff again. The
merge row comes from a dry `_yi/merge`; Merge asks the host for the merge and shows what it
said. Untracked files arrive as `A` change rows from the host's `untrackedPatch` and count
toward the project's added lines; the bar says them as shown.
