---
version: 0.1435.0
issue: Closes #2894
shares: #2893 the digest reads the card's first pick instead of the text's first line, ten lines inside digest_of
growth: +208 98 src lines for the picker and its two consumers, 115 for the tests that pin it; nothing existing was removable, the digest now reads the pick instead of the first line.
raise: tests +107
raise: comments +7
raise: over-cap +1
raise: crate tools +127
raise: crate tui +84
---

A tool call's card now draws the lines the tool picked, instead of the view windowing the
text it was handed.

The bash tool reduces its output for the model and now also records which handful of lines
stand for the call: a failing run leads with its own error and closes on its last line, a
passing run shows its ends, and every gap between the kept lines is counted. The card draws
those lines in document order with one row per hidden run, so a failing test run no longer
shows forty passing names and hides the assert that failed. The digest follows the same
pick, so the card never quotes a line the pick deliberately dropped.
