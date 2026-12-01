---
issue: Refs #2481
raise: crate runtime +46, crate tui +173, tests +31, comments +11
cut: none crates/tui/src/app/stream.rs
---
The solo TUI draws a finished reply's `html` and `svg` fences as pictures that scroll with the text into the terminal's history. Under each fence the commit adds a header and 12 rows of kitty Unicode placeholders naming one image; the installed Moli draws the fence off the frame loop at that size, and the picture is sent as a virtual placement those rows display wherever they have scrolled to. Four pictures a reply; with no kitty graphics or no installed Moli the fence stays its code alone. A terminal resize can leave a picture in history at its old width.
