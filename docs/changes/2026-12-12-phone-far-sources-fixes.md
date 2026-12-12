---
issue: Closes #2925
raise: comments +3
raise: crate acp +2
raise: crate runtime +24
raise: crate types +12
raise: tests +30
---
The review fixes for the phone's far Files, Code and Changes (#2884, merged before them).

- Changes reads git's own spellings: a name git C-quotes for its non-ASCII bytes is unquoted, a numstat
  rename (`src/{a.rs => b.rs}`, `a => b`) is the new path, and each file's patch block is found by
  its `rename to`, `+++` or header name, so a rename shows as `R` with its patch, a new file as `A`
  and a non-ASCII name under its real spelling.
- `_yi/branch_diff` takes `{"worktree": true}`: the diff runs to the working tree, its uncommitted
  edits in it, and the answer says `worktree`. The phone always asks for it; the Changes bar reads
  "with uncommitted edits" or, from a host without the parameter, "committed changes only", with the
  untracked count beside it. A `null` answer (no git history) says so instead of drawing 0/0.
- Files walks less: the walk stops whole at its entry cap, asks queued together are taken as one,
  a turn re-reads Files and Changes only once a tool that may write ended and the session is idle,
  a kept file is re-read only when its last bytes moved, a session shown in another folder walks
  once, and every `.gitignore` the walk lists has its plain names honoured under its own folder.
- What the host hid is said in a person's words ("keys: 2 hidden by the host's rules"), and the
  top folder's one hidden entry, the workspace's `.git`, is not news.
- The link coming back up reads Files and Changes again; a turn's end no longer depends on which
  of the poll's steps saw it first.
