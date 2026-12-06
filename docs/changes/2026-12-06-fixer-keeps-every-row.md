---
version: 0.1315.0
decisions: D800, D801, D802, D803, D804
issue: Refs #2546
cut: none scripts/pr_autofix.py
shares: #2635 it runs the fixer as a program in shadow beside the live pass this hardens; whichever lands second merges main and keeps both sides
decision: A worker past its attempt's deadline and a grace minute is killed with its process group and ends `slow` naming its last lines, and a pass starts by taking a stale `autofix:working` off every PR | a worker that never answered held the pass and left the label on, so the queue skipped the PR until a person looked | drop the deadline in `in_worker`
decision: What the fixer's own checks refuse in a turn (markers named by file and line, an edit inside the wall put back, a Ratchet commit the hook refuses left out by rule) goes back to the model as the next turn's task, and a refused description edit is said as its typed reason | each ended the attempt `missed` after the first turn | raise Missed again in `stage` and `accept`
decision: Deferrals never become `failed`: past eight on one head the PR waits an hour, doubling to twelve, and is one row in an alarm; a late start counts as none | eight busy-provider deferrals labelled a PR failed for the provider's fault | count deferrals toward `failed` again
decision: A ledger row the forge will not take is retried twice, then kept, signed with the job's token, in one alarm that the next pass posts from first, and that PR is not fixed again until its row is posted | the caps and the miss count read the comments, so a lost row was a paid attempt nobody counted | post once and drop the row
decision: One PR's exception, `SystemExit` included, ends that PR's turn, not the pass: its traceback goes to the log with credentials scrubbed, its working label comes off, it is one row in an alarm and its verdict is `broke`, retried after twelve hours | a forge read that exited killed a whole pass | catch per PR only `RuntimeError` again
---
The autofixer no longer goes quiet. A worker that hangs is killed at its deadline and said as `slow`; a refusal from the fixer's own checks is the model's next turn instead of a miss; a deferral never becomes a failure; a ledger comment the forge refused is kept and posted first by the next pass; and one pull request's crash ends only that pull request's turn, with an alarm row and its label taken off.
