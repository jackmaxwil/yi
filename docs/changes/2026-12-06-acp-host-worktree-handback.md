---
version: 0.1325.0
decisions: D811
issue: Closes #2706
cut: none crates/cli/tests/acp_host.rs
cut: none python/yi_sdk/tests/test_host.py
raise: crate acp +14
raise: crate types +71
raise: tests +147
decision: a `_yi/host` request for `rlm.merge_worktree` or `rlm.discard_worktree` has exactly the authority of the same request from the client's own cell, each typed in `yi-types` (`HostMergeWorktreePayload`, `HostDiscardWorktreePayload`, `HostWorktreeMerge`, `HostWorktreeDiscard`): a name reaches only the session's own finished worktree children, a plan-dispatched child's tree stays the plan's, a merge's `check` meets the gate a `bash` call with it meets before the tree is touched (the user's gate rules, the wall, the permission mode, an ask sent to the client that sent the request), and a launch wall's denied writes refuse the merge as they refuse the cell's; neither blocks, so neither joins the wait caps (revises the command verbs' part, which left both refused for want of a typed reply and a proof) | the owner, 2026-11-30, "Yes, same gates", asked whether a program outside Yi may start children, run plans and set watchers under Yi's same gates; a program could start a child with `isolation="worktree"` and never land or drop its work | drop the two rows from crates/acp's allowlist table; the verbs stay reachable from a client's cell as before
ledger+: ACP v2 server | `_yi/host` lands or drops a finished worktree child's work as data with the authority of the client's own cell, a merge's check first meeting the gate a `bash` call with it meets and its ask sent to that client (`acp_host::each_worktree_verb_answers_host_and_cell_alike`, `acp_host::a_clients_merge_check_is_asked_about_and_a_rejection_lands_nothing`, T2)
---

A program driving Yi through the SDK can now land a finished worktree child's work in its checkout,
or drop it, as a cell in the kernel can: `Session.merge_worktree(target, check=None)` and
`Session.discard_worktree(target, force=False)`, and their async twins, send `rlm.merge_worktree` and
`rlm.discard_worktree` over `_yi/host`. A merge's `check` is asked about as a `bash` call with it is,
and a rejection leaves the child's tree and branch as they were.
