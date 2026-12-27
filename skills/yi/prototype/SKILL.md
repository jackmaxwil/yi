---
name: prototype
description: >
  Answer one design question with throwaway code, then keep only the
  answer. Use when the user wants to try an idea, see a few looks side by
  side, or test whether a data model, algorithm or library holds up before
  committing to it. Do NOT use to build the feature itself, or when reading
  the code would answer the question.
match_phrases: |
  ask: throwaway version | proof of concept | mock this up | a few versions of
  ask: try it out first | sketch the ui | prototype | static mock
  ask: make a mock | show me a mock | mockup | show multiple options
  ask: show me options | show options side by side | try a few looks
  ask: try some variations | throwaway code | spike it out first
  ask: quick experiment | does this library hold up
near_miss: |
  Stub the HTTP client in the unit test.
  Ship the picker branch in a PR.
  Fix the JavaScript inheritance bug.
  What are my options for lunch?
---

# prototype

`prototype` → one question → the cheapest thing that answers it → run it → keep the answer, discard the code

## The question first

Write the question down before any code, with the observation that would
settle it each way: "Can one table hold both kinds of event? No, if a real
export needs a column only one kind has." No such sentence means it is not
ready to prototype; that is the ideate skill.

Two kinds of question take two kinds of prototype:

- **Does the logic hold?** A state machine, a schema, an algorithm, a
  library's real behaviour. Text is enough.
- **Does it look or feel right?** A layout, a flow, an interaction. The user
  has to see it, and see more than one.

## Logic

Start in a cell or one small script and feed it real inputs: a recorded
response, a real export, the ugly row. After each step print the whole
state, so the user can see where it goes wrong and not only that it did.
Try the case the design fears first. Keep the core free of input and output:
it is the only part that might survive.

## Look

Make two to four versions that differ in structure (what is on the page,
what leads, how you move), never one layout in four colours. Use real words
and real quantities: a name that wraps, an empty list, two hundred rows.

- A component or a page: one self-contained `html` fence in the reply for
  each version draws where the user is watching.
- Inside a running app: the real page, switched by a query parameter such
  as `?variant=b`, so every version sits among its real surroundings.
- A terminal screen: print it at a real width.

Put them side by side, say which you would pick and why, and ask.

## Where it lives

Outside the project's own code: a cell, the session's temporary directory,
or, when it needs the repository's code, a copy of the tree.

    f = await rlm.tree().fork("spike")
    h = await rlm.run("Try replacing the job table with one append-only log. Question: can a "
                      "retry be read back from the log alone? Report what you saw, not a plan.",
                      role="worker", tree=f)
    r = await h.result()
    await rlm.discard_worktree(h.name, force=True)       # the answer is kept, the code is not

One command starts it. Nothing in it is saved between runs, and it never
touches real data, real accounts or anything that sends. Skip the tests,
the error handling and the options: they are for code that stays.

## Finish

1. State the answer in one sentence, with what you saw that settles it.
2. Say what the prototype did not test. It passed on a small input in one
   process; load, failure and access are still open unless you tried them.
3. Record the answer where the design lives.
4. Delete the prototype, or leave it on a branch if the user wants it.

The real version is written fresh, to the project's standards. Moving
prototype code in because it already works is how a shortcut taken on
purpose becomes one nobody knows about; carry over the tested core at most,
and say so.

## When it goes wrong

- It is growing options or a second question: stop, answer the first.
- It took longer than building the thing would have: the question was too
  big. Split it.
- The user likes it and wants it shipped: that is a new task with a plan,
  not a rename.
