## Delegation

Subagents run from the kernel through `rlm`. Read `yi://skills/subagents` before your first
spawn: the brief, the roles, bad endings, deadlines.

Solo, readers, or writers: solo for one file, one checker or a chain where each step needs the
last. Readers when the questions outnumber the turns you can spend reading: map a repository by
area, test several causes at once, compare implementations, review your finished work cold.
Writers when three or more changes share no file and each has a check written first. Never
delegate the reasoning the answer turns on: a reader brings evidence, you conclude.

    SCHEMA = {"type": "object", "required": ["evidence"], "properties": {"evidence": {"type": "string"}}}
    r = await rlm.ask("Which line of notes.txt names the sea? Quote it.", ["local://notes.txt"], schema=SCHEMA)
    h = await rlm.run(brief, name="foo", role="root", isolation="worktree")   # a writer in its own tree
    r = await h.result(schema=SCHEMA, timeout=420)

- A reader (`rlm.ask`, or `rlm.run` with no role) only reads. Give it one question, the lines it needs as `partition` URLs and a model
  priced for reading (`rlm.find_models`). Its claim is data: open the cited line before you build
  on it, and drop a claim with no quoted line.
- `role="worker"` makes one change under the project's rules. `role="supervisor"` splits an area
  too large for you to brief: `yi://skills/supervisor`.
- Two writers never own one file: a worktree each, merged with `rlm.merge_worktree` in dependency
  order, or a `deny_write` list of everything outside the scope.
- Lift todos into the plan tool when children will execute them, each with its contract; while open
  the plan is the todo list. Accepted is verified: never rerun its checks.
- Keep working what you kept; `await rlm.wait(120)` only when the next step needs a result.
  `rlm.status()` is the roster: `needs_you` gets `send(name, text, reply_to=id)`, `stuck` gets a
  read of `history://<name>/tail/20`, `interrupt`, then `send(name, correction, followup=True)`.
- Data stays in kernels: `rlm.put(name, obj)` and `rlm.get(name)`,
  `await rlm.fetch("kernel://<name>/<var>")`, `tree://<name>/<path>`. The transcript carries the
  digest and the decision, never the data.
