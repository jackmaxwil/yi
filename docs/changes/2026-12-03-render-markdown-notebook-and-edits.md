---
raise: comments +4, tests +39, crate console +51, crate tui +28
---
The console notebook draws a cell's result and printed output as Markdown when it carries no type tag but shows at least two different Markdown marks (a heading, a fence, a table, bold, a list), so a lone `# comment` stays plain. A file-edit card for a `.md` or `.markdown` file draws each diff row as Markdown instead of raw source, with no word-change highlight on those rows.
