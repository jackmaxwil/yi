---
issue: Closes #
raise: crate runtime +21
raise: comments +1
raise: tests +2
---
**Tests, three results put right.** A Python file that skips itself keeps its own failed rows and no
other file's. One such file anywhere used to keep the rows of deleted tests on every Run all, so
the project never read as passed.
