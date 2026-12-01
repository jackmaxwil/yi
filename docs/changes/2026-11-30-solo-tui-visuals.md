---
issue: Refs #2481
raise: crate runtime +69, crate tui +331, tests +123, comments +27
cut: none crates/tui/src/app/stream.rs
---
The solo TUI draws a reply's `html` and `svg` fences as pictures in place, each under the text that leads to it, scrolling with the text into the terminal's history. Each fence renders as a header and 12 rows of kitty Unicode placeholders naming the image its whole body is drawn as, and its raw code is not shown; the installed Moli draws the fence off the frame loop at that size, and the picture is sent as a virtual placement those rows display wherever they have scrolled to. With pictures on, a reply commits nothing from its first visual fence on until it ends, so a fence is never split across stream commits; until then that part streams in the live region. Four pictures a reply; with no kitty graphics or no installed Moli the fence stays its code alone. A terminal resize can leave a picture in history at its old width.
