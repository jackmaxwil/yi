---
growth: +237 weighed the per-row renderer against reusing the existing Markdown table renderer
raise: crate console +51, crate tui +186, tests +126, comments +4
---
The console notebook draws a cell's result and printed output as Markdown when it carries no type tag but shows at least two different Markdown marks (a heading, a fence, a table, bold, a list), so a lone `# comment` stays plain. A file-edit card for a `.md` or `.markdown` file draws diff rows as Markdown, with no word-change highlight on those rows. Each hunk preserves fenced code and draws tables with their source rows, including removed and added rows.
