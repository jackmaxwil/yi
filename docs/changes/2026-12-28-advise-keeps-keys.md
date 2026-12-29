---
issue: Refs #1912
raise: crate runtime +25
raise: crate tools +10
raise: tests +95
raise: comments +2
---
`advise` no longer sends keys to the second model. What the person typed, Yi's commands and their output, the diff, the plan and the code map all have key-shaped text marked out before any cut, and a changed file that is kept for keys, such as `.env`, is named with its text held back. When Yi cannot build what marks them, the ask is refused.

The diff an advisor reads no longer depends on a person's own git settings. With `diff.noprefix`, `color.ui=always` or `diff.external` set, no file name in it could be read, and the advisor was told that Yi had edited nothing.
