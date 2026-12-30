---
version: 0.1659.0
decisions: D990
issue: Closes #3322
decision: a run that cannot write expects no spec: in ask mode with nobody to ask and no allow rule given ahead, a request that lists items gets no spec prelude and its stop is not refused for a missing spec (narrows D546) | of the review bot's recorded runs, 797 of 1,909 readers and 1,216 of 4,572 refuters had their answer held for a `check.py` they may not write and a freeze Yi refuses them; held readers took a median of 14 turns against 7 | drop the `can_write` test at the top of `spec_prelude`
raise: comments +2, tests +33, crate runtime +19
ledger+: spec (harness-run requirements check) | a run that cannot write (ask mode, nobody to ask, no allow rule) expects no spec (`ask_drive::a_run_that_cannot_write_is_not_held_for_a_spec`)
---
**A read-only run answers at once.** Yi asks for a check script when a request lists two or more
things, and holds the answer until there is one. A run started with `--confirm` and no terminal may
not write that script, yet it was held for it all the same. The lines a diff removes count as list
items, so the review bot met this on two of every five reads.

Such a run is now neither told to write a check nor held for one. A run that can write, or that was
given an `--allow` rule, works as before.
