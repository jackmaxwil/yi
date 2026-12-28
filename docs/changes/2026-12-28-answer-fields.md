---
version: 0.1643.0
issue: Closes #3302
cut: none python/yi_runtime/src/rlm/__init__.py
raise: tests +29, crate runtime +33
---
**A subagent's answer reads where you look for it.** With a `schema`, the fields of the answer sat
one level down, under `json`, and `r.get("findings")` said nothing was there: four good answers
were read as four failures. `r["findings"]` now works beside `r["json"]["findings"]`. A field named
like one of the reply's own keys stays under `json`, and a row says so.

Answers no longer come back as JSON inside a string where the schema asked for plain words. The
help for `rlm.ask` says how to hold a subagent to the lines it was given and how to check its quotes.
`yi.verify_quotes` dropped every true quote from a range of lines that did not start at line 1, in
recipes too; it now reads the quoted line in the whole file.

Three messages name the real next step. A line range that runs past the end of a file is refused
with the range that works. A cell that stopped early is no longer blamed on the 600 second limit
alone. After a refused login the hint is to ask before moving the work to another provider.
