---
version: 0.1314.0
issue: Closes #2674
raise: crate runtime +37, tests +18
ledger~: model show tool | no other session carries its text, and its text is locked | no other session carries its text, which tells the model to bring the user along by drawing work that has a look as an `html` or `svg` fence and points at a `yi://tools/show` guide (picture or show, fences that draw, what each refusal asks of it next), and its text is locked
---
A session whose user watches it on a display (the console or Yi Desktop) is now told to bring them along: the `show` tool's text says to draw work that has a look (a page, a UI, a chart, a diagram) as an `html` or `svg` fence in the reply, and to put the file worth reading in front of the user. Its guide, one `read("yi://tools/show")` away, says when to draw and when to show, which fences draw (self-contained, SVG over canvas, at most 16,384 characters), and what to do when nothing was shown. Sessions without a display, `yi ask` and the bots included, read none of it.
