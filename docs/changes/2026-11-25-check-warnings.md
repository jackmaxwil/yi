---
version: 0.1194.0
decisions: D642
issue: Closes #2360
growth: +4 a red accept command under a supervisor rides the row's ending line as a warning. Weighed and left out: a row no command judged closing itself, which needs a new kind of acceptance in saved plan data; nothing was deletable, since the failing path stays for a root
decision: Under a supervisor a row's red accept command is a warning beside the row's result, not a failure | the owner's limit, quoted in #2360: a check does not cover every kind of work, not everything can be proven with a command, and some work is subjective, so a check warns and never blocks | delete the `supervised` arm in the engine's finish hook; a root's rows never took it
cut: none crates/runtime/src/plan/finish.rs
shares: #2446 both add text to the design doc, in different sections
ledger+: plan: git-tracked document + step table + dispatch | under a supervisor a row whose accept command is red is accepted with its product named and a `warning: its check is red: …` line carrying the command's output, cut at the cause cap with a row naming the artifact that holds the rest, and rows waiting on it start; a critical contract item still fails its row and a root's row still fails on a red command
raise: crate runtime +18, crate tools +2, tests +96
---
Under a supervisor a row whose accept command comes back red is no longer failed (#2360, stage 4 of #2355). The engine accepts the row, names its product, and adds `warning: its check is red: …` with the command's output to the ending line the supervisor reads; past 500 characters the warning is cut with a row naming the plan artifact that holds the rest. Rows waiting on it start. The owner set the limit this follows: a check does not cover every kind of work, so under a supervisor it warns and never blocks. What blocked before still does: a root's row still fails on a red command, a critical contract item still fails its row under any owner, and a `check` on a full child spawned by `rlm.run` still withholds its result while red. The issue asked how a red non-critical contract item reaches a parent today: as the tail of the accepted line, "Not passed, and not covered by this: <ids>.", which is unchanged.
