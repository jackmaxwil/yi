---
issue: Closes #
raise: crate runtime +25
raise: comments +2
raise: tests +21
cut: desktop/crates/ui/src/menu/context.rs | let (first, last) = part.split_once('-').unwrap_or((part, part)); | a second reader of an address's lines; the menu now asks `address::thing::lines`, as the others do
---
**Tests, three results put right.** A Python file that skips itself keeps its own failed rows and no
other file's. One such file anywhere used to keep the rows of deleted tests on every Run all, so
the project never read as passed.

Where nextest runs a library and a program of one package that are named alike, it does not say
whose result one is, so a test name both have is a row in each and both rows show the worse of the
two. That now holds where nextest tries a failed test again: a pass at the second try in one no
longer hides a failure in the other. Rows are shared in the same way where a `[[bin]]` table gives
the program of `src/main.rs` another name.

On the Mac and the phone, a failed test added to the chat opens at its line again, its peek shows
that line, and the model gets a link to the line alone. The test's name, which tells two failures
on one line of a helper apart, had become part of the link and hid the line.
