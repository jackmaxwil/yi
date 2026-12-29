---
name: architecture
description: >
  Find where a codebase's structure costs the most, and the fix worth
  making. Use when the user asks to improve the architecture, untangle a
  subsystem, decide where a boundary goes, make code easier to test or
  change, or plan a large refactor. Do NOT use to rate a repository (that
  is assess), shrink one diff (simplify), or hunt bugs (code-review).
match_phrases: |
  ask: improve the architecture | untangle | module boundaries
  ask: refactoring opportunities | too coupled | plan a refactor
  ask: restructure this module | split this module | rethink the architecture
  ask: architecture review | architectural proposal | codebase architecture
  ask: refactor the subsystem | large refactor | big refactor
  ask: restructure the code | where should boundary go | tightly coupled
  ask: hard to test code | hard to change code | propose design for system
  ask: rethink the system | where should this module live
near_miss: |
  Which module defines the picker?
  Split this string on commas.
  Who did the architecture of the opera house?
  Is the test file too long?
  Where do penguins live?
---

# architecture

`architecture` → where change hurts → read those places → candidates → the user picks → design it → stages

Nothing is edited until the user picks a candidate.

## Look where change happens

Structure matters where people keep changing things; an ugly file nobody
opens costs nothing. Ask the history first:

    git log --since=6.months --format= --name-only | sort | uniq -c | sort -rn | head -30

Files that change together without importing each other share a decision
nobody wrote down. For one hot file:

    git log --since=6.months --format=%H -- src/orders.py |
      while read -r c; do git show --format= --name-only "$c"; done | sort | uniq -c | sort -rn | head

Read the project's own design notes and decision records before judging: a
shape that looks wrong may be a recorded choice. Name it and say whether
its reason still holds; never reopen it silently.

## What to look for

- **Shallow modules.** The interface is nearly as large as what it hides, so
  a caller must know the inside anyway. A deep module does a lot behind a
  small interface.
- **One change, many files.** Trace the last real feature: how many files
  did it touch, and how many only passed a value along?
- **Leaked decisions.** A format, an order of calls or a magic value known
  in several places. It belongs to one.
- **Tests that need the world.** If testing a rule takes a database and a
  clock, the rule is tangled with them.
- **Two of the same.** Two mechanisms for one job, each with its own bugs.
- **A seam with one side.** An interface with one implementation and no
  second in sight is a cost with no return.

Two tests settle most arguments. Deletion: imagine the module gone. If the
complexity vanishes, it was a pass-through, so remove it; if it reappears in
every caller, it earned its place. Substitution: swap what is behind the
interface. If callers would notice, the interface leaks.

On a large codebase send one reader to each hot area at once, with the list
above and the demand for quoted lines, and open every quoted line yourself
before it becomes a candidate.

## Candidates

Offer three to five, best first. Each one, briefly:

- the friction, with `path:line` and a real change it made harder
- the shape now and the shape after, as a small diagram when that is quicker
- what gets deleted
- what it makes possible: a test, a feature, a file nobody has to open
- the cost, the risk, and how many callers move
- your confidence, and what you did not read

"Leave it alone" is a real answer. Say so when the code is fine, or when the
churn is a phase that has passed.

## Design the pick

Once the user picks, sketch the new interface two different ways before
choosing: the smallest one, and the one that makes the commonest caller
trivial. Write a real call site for each; the better design is the one whose
call site needs no comment. The ideate skill takes over when the choice has
forks only the user can settle. Get a second opinion with `advise` before
you deliver the design: a boundary is hard to move once callers rest on it.

Then stage it, so the program works after every step:

1. Pin today's behaviour with tests at the interface that will survive.
2. Add the new shape beside the old one.
3. Move callers in groups, the check green after each.
4. Delete the old shape. A refactor that stops at step 3 left two of the same.

Behaviour changes and moves never share a commit. A recorded decision that
this reverses gets a new record saying why.

## Report

What hurts most and why, the candidates in order, your pick. Say what you
read and what you skipped: a verdict on a whole codebase from six files
names the six files.
