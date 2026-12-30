---
name: harness
description: >
  Follow the attached repository's own rules and check. Use when a repo has
  AGENTS.md or CLAUDE.md, when a nested package has its own instruction file,
  when a rule and the code disagree, or when a repo has no instruction file.
  Do NOT use to invent this agent's house check or to write a harness unasked.
match_phrases: |
  ask: follow the repo's rules | follow the repo's instructions | what does AGENTS.md say | read the CLAUDE.md file
  ask: the rule and the code disagree | the repo has no instruction file | follow the project's own check
  ask: run the repo's own check | what are the repo's conventions | apply the nested instruction file
  ask: the repo's harness says | is there a harness for this repo | the repo's committed instructions
  ask: what does the project's guide require | follow the repository's rules
near_miss: |
  Which rules govern a chess knight move?
  Write instructions for a paper airplane.
  Read the poem about the autumn wind.
  Check the weather for Sunday in Lyon.
  Describe the instructions for a plum tart.
---

# harness

The committed `AGENTS.md` and `CLAUDE.md` of the attached repository are the rules, every line of them. A nested file loads when a file in its directory is touched. Yi holds you to them in three places:

| Where | What happens | What you do |
|---|---|---|
| a call that a line forbids | `Denied by rule <file>:<line>: …` | do the work another way; if it cannot be done without this, make the same call again and the user is asked |
| the end of the work | `Not finished. Fix this, then finish:` with the check's output, a rule and the changed line that breaks it, or a protected file that changed | fix each one and finish again |
| nobody to ask, or a rule no model could judge | the message says so | leave it undone and name it in the report, with the rule; do not call the work done |

Yi runs the repository's check itself on the files as they are. Running that exact command alone first saves a second run when it passes.

Never reach a forbidden result by a different spelling, a script or Python: the command is judged by what it does, and protected files are compared at the end. Do not edit the instruction files unless the user asked; the user is asked again when you do.

When no instruction file applies, follow the existing code, then portable core practice. Do not invent a check the repository does not have, and do not write `AGENTS.md` or `CLAUDE.md` unasked.

When a rule and the code disagree, ask with `ask_user`: follow the code and edit the rule; make the new work follow the rule and leave the rest; or follow the rule and refactor what exists.
