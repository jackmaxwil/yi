---
version: 0.1201.0
issue: Closes #2505
raise: tests +13
---
Three tests that held only on macOS now hold on Linux, with no product change. The `_yi/host` replay masks `tree.diff`'s `would_conflict` as it masks commit ids, when it is null or a list: a git before 2.38 has no `merge-tree --write-tree`, so the host answers null, unknown, where a newer git answers `[]`, and the forge runner's git is 2.34.1. The SDK's tree twin accepts either the same way. `committed_updates_include_ordered_model_and_tool_entries` answers the bash permission ask that rides its config replies: off macOS bash has no sandbox, so it asks after its in-progress update, and the unanswered ask held the turn past the read deadline.
