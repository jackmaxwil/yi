---
name: ideate
description: >
  Turn a rough idea into a design: diverge, cut, grill, write it up. Use
  when the user wants to brainstorm, explore options, pressure-test a
  proposal, be grilled on a plan, or decide what to build before anyone
  builds it. Do NOT use for a small clear request (do it), or to break
  settled work into steps (that is the plan or tickets skill).
match_phrases: |
  ask: brainstorm | ideate | pressure test | grill me | poke holes
  ask: think through this | what should we build | explore options
  ask: challenge this plan | find the holes | stress test this design
  ask: propose a design | propose options | multiple options | steelman
  ask: what other ideas | adversarially review | adversarial review
  ask: review the plan | review design | help me design
near_miss: |
  Implement the option we picked.
  Any idea what time it is?
  Turn this design into an implementation plan.
  Fix the typo in the design doc.
---

# ideate

`ideate` → ground → diverge → converge → grill → write up → stop

Nothing is built here. The output is a design the user agreed to, and the
session ends on it unless they ask for the next step. A request that is
already small and clear skips all of this: say so and do it.

## The bar

A good design is a few general pieces that combine, not a list of features.

1. Find the fewest primitives that make every feature a combination of
   them, and prove it with a table: the capability, what it is composed
   from, and whether each piece exists already (✓) or is new (✚). A feature
   that is not a combination has to justify a new piece.
2. A new piece pays for itself by absorbing something that exists.
   Generalize what is there before adding beside it.
3. The same pieces work at every size. The small case is the large one with
   a count of one, never a separate mode.
4. Borrow proven designs by name (a queue, a write-ahead log, a supervisor
   tree, a controller loop) and state the one deliberate difference and why.
5. Name things in the standard terms of the field. An analogy is not a
   name. A word the user coined stays exactly as they said it.

## Ground first

Read before proposing. Every ✓ carries the `path:line` it rests on; a piece
you have not opened is marked unread, not ✓. Recount each number at its
source and estimate from typical values, never from a limit. Look up
anything a file, a command or the web can answer: only decisions go to the
user. Earlier sessions may have settled part of this; `session_search`
finds them.

Then question the premise, once, before any solution: what happens if
nothing is built, who feels the pain today and what they do instead, and
whether the request names a problem or somebody's first solution to it.

## Diverge

All the ideas before any criticism of them. Write journeys (who, doing
what, where it hurts) and give each pain point its evidence. Include doing
nothing, the smallest thing that could work, and one version that removes
something.

One mind anchors on its first idea, so on a large question ask three to
five readers at once, each from a different angle, none told of the others:

    angles = ["the smallest change to what exists", "what could be deleted instead",
              "how a mature system in another field solves this", "what breaks at 100 times the size"]
    problem = "Problem, constraints and paths to read go here, with no hint of your own answer."
    async def propose(angle):
        return await rlm.ask(f"{problem}\nPropose two or three designs from one angle only: {angle}. "
                             "Quote path:line for what exists.")
    ideas = await rlm.map(propose, over=angles)

## Converge

Give every idea one verdict and its reason:

| Verdict | Means |
|---|---|
| KEEP | earns its place as a piece of its own |
| MERGE | an option on another piece |
| RECIPE | a documented combination, no code |
| FREE | falls out of the others |
| EXISTS | already there; name where |
| DEFER | right, not yet; name what would bring it back |
| CUT | gone, with the reason |

Cut your own first draft hardest; it is always the most overbuilt. Rank
what is left by criteria you state, then recommend one. A list of options
with no pick is unfinished.

## Grill

Ask in rounds of three or four questions, then stop and wait. Each is a
real fork: the design changes with the answer. One with a conventional
answer is stated as an assumption, not asked.

- Open with the sharpest evidence: a number, a line of code, two earlier
  answers that contradict each other.
- Give two to four options, each with what it costs or buys, and mark one
  `recommended` only with the reason you would pick it. Show a small mock or
  snippet when they differ in how they look. Ask with `ask_user`: a marked
  option is taken when no answer comes in time, an unmarked question waits.
- Ask in plain words. If a question needs a paragraph of setup, the setup
  is the answer to something you should have settled yourself.
- Open the next round with one line recording the answers, then go after
  their weak points: the cost at the small end, what must exist on day one,
  what pays for it, who decides, how it is undone.
- Ask only what the last answers unlocked. Stop when no open fork would
  change the design, or when the user says enough.

When the user says a question is framed wrong, start again from the problem
instead of defending the frame. When they say it is overbuilt, cut it and
list it under "Not building".

## Write up

Before you deliver, get a second opinion with `advise`: name the pick, the
ideas it beat and what would change your mind. Fold in what holds up and say
in a line what you took and left.

Short for a small decision, long only when the design is. Use the sections
that carry something:

- the answer first: what to build, in three sentences
- the problem, with its evidence
- the pieces: each one's shape, what it does, ✓ or ✚
- the composition table
- one or two worked examples, traced from the user's action to the result
- what this deletes or replaces
- build order: each stage usable by itself, the worst pain first, with the
  check that proves it
- decisions, the user's in their own words, each with the alternative it beat
- terms, when the design needed new ones: one line each
- open questions, and what would answer them
- not building

A picture beats a paragraph for a flow or a layout: an `svg` fence in the
reply draws where the user is watching. Save the write-up where the project
keeps its designs, or outside the repository when it has no such place;
commit it only when asked.

## Hand over

Name the next step and let the user choose it: `prototype` when one
question can only be settled by trying, `tickets` when others will do the
work, `plan` when this session or its children will. A brief for another
session carries the goal, the decisions with their reasons, the paths to
read, what is out of scope and the check that ends it, because that session
sees nothing of this conversation.

## When it goes wrong

- The user answers something you did not ask: that is the real question. Go there.
- Every option looks the same: they are. Pick one, state it, ask the fork behind it.
- The table has more ✚ than ✓: go back to the code, you are designing beside it.
- You cannot say who has the pain: stop and ask that before anything else.
