---
issue: Closes #
raise: crate runtime +25
raise: comments +2
raise: tests +21
---
**Tests, three results put right.** A Python file that skips itself keeps its own failed rows and no
other file's. One such file anywhere used to keep the rows of deleted tests on every Run all, so
the project never read as passed.

Where nextest runs a library and a program of one package that are named alike, it does not say
whose result one is, so a test name both have is a row in each and both rows show the worse of the
two. That now holds where nextest tries a failed test again: a pass at the second try in one no
longer hides a failure in the other. Rows are shared in the same way where a `[[bin]]` table gives
the program of `src/main.rs` another name.
