---
name: debug
description: >
  Reproduce, isolate and root-cause a failure with the commands this
  repository gives you, one hypothesis at a time. Use when a test fails,
  a panic or a compiler error appears in a result, a command behaves
  differently from what the code says, or the user reports a bug. Do NOT
  use to prove a change works (that is the verify skill).
match_phrases: |
  ask: panicked at | error[E | thread ' | test result: FAILED | figure out why
  ask: diagnose the failure | debug the failure | my build is failing
  ask: weird error | test failed | fix error | getting this error | same error
  ask: find out why not working | stopped working | didn't work | still broken
  ask: didn't fix | what broke | find root cause | investigate
  ask: why does it keep failing | visual bug | isn't working
near_miss: |
  Add a debug flag to the CLI.
  How many weird words are in this list?
  Prove that the new picker works.
  Turn on debug logging in the config.
  Find out how this works.
---

# debug

`debug` → reproduce → one hypothesis → kill or confirm → root cause across callers → regression seen red

## Reproduce first

The smallest form that still fails, in this order of preference: one test,
one command, one script. Until you have a reproduction you have a report.

```
pytest tests/test_x.py -k <name> -x        # or: cargo test <name>, go test -run <name>, npm test -- -t <name>
RUST_BACKTRACE=1 cargo test <name>          # the stack, where the runtime offers one
<the failing command, verbatim, from a fresh shell>
```

Read what the failing run left before the diff: its log, its output, the
files it wrote, a screenshot of the screen it drew. For a race, the
evidence is in the run, not in the code.

## One hypothesis at a time

Write the hypothesis in a sentence the reproduction can kill. Test it.
Let the result kill or confirm it before the next. Never stack two
speculative fixes; never re-run an identical command hoping for a
different answer; never diagnose from the diff when the run left evidence.

A tool call that failed is read in the tool's own error text before it is
called again: an unknown flag, a filter that matched nothing, a path that
does not exist are all named there.

## Root cause across callers

When the cause is found, `grep` every caller of what you are about to
change. A guard where all callers route through beats a guard
per caller; the report named one symptom of a shared cause, and fixing only
the named path leaves the siblings broken.

## The regression test, seen red

Write the test that fails for the cause's own reason. Revert the fix, run
the test, watch it fail, restore the fix, run it again. A test that passes
on the first try against broken code proved nothing.

## When the gate is red after your change

It was your change. Fix the code, never the baseline, never the test. The
one exception is a gate that measures wall time (startup) under a
concurrent build; re-measure idle before believing it, never to explain
away a number that stays high. A stale-cache theory is tested by
`touch`ing the changed source file and re-running, not by believing it.

## When the failing thing is Yi

A refusal, time limit, kill or crash that came from Yi's own tools, and that
neither the task nor this project's code explains, is not this project's
bug. Stop debugging the project: read `yi://skills/unblock`.

## Sandbox denials are not bugs

`PermissionDenied` on a socket bind, a network call or a write outside the
working tree inside auto mode is the sandbox. Name the denial; it says
nothing about the code.
