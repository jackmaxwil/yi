---
name: harness
description: >
  Follow the attached repository's own rules and check. Use when a repo has
  AGENTS.md or CLAUDE.md, when a nested package has its own instruction file,
  when a rule and the code disagree, or when a repo has no instruction file.
  Do NOT use to invent this agent's house check or to write a harness unasked.
---

# harness

The attached repository's committed instruction files are the harness. Follow them to the T. Nested files load when a file in that directory is touched. A clear forbid is refused. A judgment line stays with the model.

When no instruction file applies, follow the existing code, then portable core practice. Do not invent a check the repo does not have. Do not write `AGENTS.md` or `CLAUDE.md` unless asked, and then only after the user accepts a draft.

If a rule and the code disagree, ask: follow the code and edit the rule; make the new work follow the rule and leave the rule and old code; follow the rule and refactor existing code.

After a change, run the repo's own check. Done is refused until that command has exited 0 since the last edit.
