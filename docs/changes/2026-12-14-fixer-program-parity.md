---
issue: Refs #2746
cut: none scripts/pr_autofix.py
---
The fixer gained a wait today (#2937): a head that main's own red stopped waits, unpaid, while main still fails one of those gates, and the pass learns which gates main fails by running main's guardrail scripts in a scratch worktree of it. The fixer's program decides with the pass's own code, so it inherited the rule, but in shadow it can make no worktree and run no gate: the worktree's temporary path was on no tape, so every pull request waiting on main's red would have read unread for the day. The live pass now tapes main's failures the way it already tapes its conflict read and its build, and the program reads them back from there. The other fixer changes of the day (#2976, #3002, #3007, #3008) decide inside the fix after its launch, which the shadow reads as the worker's outcome, so the program needs nothing for them; #2977 is a build script's and not the fixer's.
