---
version: 0.1638.0
issue: Closes #3295
raise: tests +74
cut: crates/runtime/src/testing.rs | done.last &= at.len() < 2; | no result at a second try is taken for the last word any more, so nothing is left to take back
---
**Tests, two results kept.** A Python folder that its `conftest.py` skips is named without its files,
so that run drops no row at all; a failed test in it used to go from the list, though it never ran.

Where nextest tries a failed test again, a pass at the second try in the program no longer hides the
failure of the same test in the library. That goes for a module that both have, whose tests are one
row, and where a `[[bin]]` table gives the program of `src/main.rs` another name. A test that passes
at its second try everywhere still reads as passed.

A finding made of a failed test that was added to the chat points at the line alone, without the
test's name.
