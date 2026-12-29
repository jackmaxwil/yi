---
name: advise
description: >
  Get a second opinion on a plan, design or stuck fix. Use before a
  plan of several steps, a design that is hard to undo or a proposal is
  delivered, when one failure has survived two fixes, or when the person
  asks what another model thinks. Do NOT use to check finished work
  against its criteria (that is the review skill).
covers: tool:advise
match_phrases: |
  ask: second opinion | get advice | ask the advisor | another opinion
  ask: what would another model say | ask another model | sanity check this
  ask: critique the plan | critique this design | critique the proposal
  ask: is this the right approach | are we on the right track
  ask: ask for advice | outside view | fresh pair of eyes
near_miss: |
  Give me advice on what to cook tonight.
  Which model did you use for the last answer?
  Write an advice column for the newsletter.
  Add an advisor field to the student record.
---

# advise

`advise(question, turns)`: another model reads what the person typed, your
latest work, the diff and the code, looks further for itself, and answers
once. The person's own form is `/advise [question]`.

## Which one

| You want | Use |
|---|---|
| a judgement while the direction can still change | `advise` |
| finished work checked against its criteria | the review skill |
| facts from files you have not read | a reader subagent |
| a choice only the person can make | `ask_user` |

Advice is never permission. A yes from the advisor does not stand in for the
person's.

## Ask when it is cheap to turn round

- Before the first step of a plan with several steps, and before you deliver
  a proposal, a design or a brainstorm.
- When the same failure is back after a second fix. Ask before the third.
- Not for a routine step, and not for anything one command settles: run it.

## Write a question it can disagree with

Name the decision, the options you weighed, and what you ruled out and why.

- Weak: "Is this plan good?" It will find something nice to say.
- Strong: "Cache parsed files on disk or in memory? I chose disk because the
  process restarts between calls. I ruled out a daemon as one more thing to
  keep alive. What breaks first?"

It sees the conversation and the diff. What it cannot see is what you only
thought, so say that part. Raise `turns` when the decision was made earlier
than the last three things the person asked.

## Weigh the answer

1. The person's words win. Drop a point that contradicts them.
2. Check a point at the address it gives before you act on it. A point marked
   "my judgement" is a view, not a finding.
3. Say in a line what you took and what you left, and why.
4. You conclude. Never answer the person with "the advisor said so".

Ask again only when the work has changed since.

## When it goes wrong

- **"the same model as this session"**: agreement is weak evidence. Ask it what
  would make the choice wrong, or suggest the person names another model under
  `models.advisor`.
- **`models.advisor` names a model that did not resolve**: the setting is
  wrong. Say so to the person.
- **It is still working**: carry on with work the answer would not change. The
  answer comes as a message.
- **It ended with no answer**: the line says why; a model whose login is missing
  ends here. Go on without it, or ask once more. Never loop.
- **It judged the wrong thing**: it had no question and guessed. Ask with one.

A project's `ADVISOR.md` tells its advisor what to watch for. It is read only
from a committed file, or one the person let in with `yi trust`; the answer says
when it was not read.
