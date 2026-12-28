---
version: 0.1637.0
issue: Closes #3291
shares: #3141 it adds language help; this makes its ask read a line that a test's name follows
raise: crate runtime +31
raise: comments +3
raise: crate console +8
raise: crate tools +5
raise: tests +36
cut: desktop/crates/ui/src/menu/context.rs | let (first, last) = part.split_once('-').unwrap_or((part, part)); | a second reader of an address's lines; the menu now asks `address::thing::lines`, as the others do
cut: none crates/runtime/src/testing/book.rs
cut: none crates/runtime/tests/testing.rs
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

A stop that could not reach every program a run started says so in a row of the pane, where it read
as a plain "Stopped". The three seconds a stop goes on looking for new programs are now counted from
the first list of what runs, so a Mac or a server slow to give that list is not told of a stop that failed.
