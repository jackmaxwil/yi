---
version: 0.1594.0
decisions: D930
issue: Closes #3196
decision: a heading in the terminal sits on the block it heads, a fourth-level one is bold and grey, and a paragraph's first line that is only bold is drawn as one | the owner, 2026-12-23: "better differentiating Markdown headings h1, h2, h3, h4 [...] and potentially on TUI as well", then "Build B" to a proposal naming the three; a fourth-level heading was italic, like any sentence, and 6% of 956 recent replies head a section with a bold line | put `b.blank()` back at a heading's end, and drop `heads` with its three readers
raise: comments +9
raise: crate tui +143
raise: tests +89
cut: none crates/tui/src/markdown.rs
ledger~: TUI | the composer word-wraps a typed paragraph | a heading sits on the block it heads, the smallest bold and grey, and a line that is only bold is drawn as one, in text that has scrolled away as in a redraw (`markdown_render::a_heading_sits_on_its_block_and_a_bold_line_is_the_smallest_one`, `streaming::a_heading_scrolls_away_against_the_block_it_heads`, T0); the composer word-wraps a typed paragraph
---
In the terminal a Markdown heading, at any level, sits on the text it heads, with no empty row between. The smallest heading is bold and grey; it was italic, and read as an ordinary sentence.

A line that is only bold, which Yi writes over a short section, is drawn as that smallest heading on a row of its own. Bold words inside a line, a list or a quote look as they did.

While a reply streams in, a heading waits on screen for the block under it, so the two scroll away together and a redraw gives the same rows.
