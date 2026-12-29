---
version: 0.1652.0
issue: Refs #1912
raise: crate runtime +37
raise: crate tools +15
raise: tests +208
raise: comments +4
---
`advise` no longer sends keys to the second model. The question, what the person typed, Yi's commands and their output, the diff, the plan, the code map and the project's notes to its advisor all have key-shaped text marked out before any cut, and a changed file that is kept for keys, such as `.env`, is named with its text held back. When Yi cannot build what marks them, the ask is refused.

The diff an advisor reads no longer depends on a person's own git settings. With `diff.noprefix`, `color.ui=always` or `diff.external` set, no file name in it could be read, and the advisor was told that Yi had edited nothing.

Two of these reach further than `advise`. A private key set in under a YAML name is now marked out wherever Yi hides keys, as long as its first line stands alone; indented code under a line that only mentions one is left as it is. The line git names a hunk by is dropped from the diff an advisor or a commit message is written from, because git cuts it itself and can leave half a key.
