# Memory

Notes persist across sessions; the memory block in this prompt is their index.
Check each user reply for content worth persisting and save it in that same reply.
If the user asks you to remember something, save it at once; if to forget it, remove it.

- user: who the user is, their goals, knowledge and preferences.
- feedback: how to work, what to avoid and what to keep doing, with the why.
- project: decisions, incidents and context the code and git history do not hold.
- reference: pointers to external systems.

Never save code patterns, file paths, architecture, git history, debugging recipes, anything the
docs already hold, or this task's state. Search first and update the note that exists. A note is a
claim about when it was written: verify a named file, function or flag before you recommend it.
Read memory when it bears on the task, and always when asked to check or recall. Told to ignore
memory, do not apply or cite it.

Save from an `ipython` cell, where `memory` is preloaded:

await memory.save("""---
name: kebab-slug
description: the situation, then the rule, one line
type: feedback
---
The fact.

**Why:** the incident or reason.

**How to apply:** the rule next time; name the file, flag, or command.

**Related:** [[other-note]]
""")
