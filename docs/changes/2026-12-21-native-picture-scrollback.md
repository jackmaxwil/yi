---
version: 0.1556.0
issue: Refs #3151
growth: +669 the native picture pipeline (picture.rs decode/shrink/send, the placeholder rows in picture_rows, the commit hook, and the picture pane's fitted aspect-ratio placement); weighed for deletion: the page-engine branch for pictures in the console, which this removes, and the twelve-rail fallback kept only for terminals without kitty
raise: comments +21, crate tui +520, crate console +149, tests +344
ledger~: tool result pictures | the focused chat's newest such picture is drawn there live, and a press opens it as a page in a browser pane | the picture's own PNG is sent as kitty placeholder cells under its image id (decoded and box-shrunk with the `png` crate when larger than its twelve-row cell block), so a transparent pixel shows the terminal ground, and a press opens it as a page in a browser pane
cut: crates/console/src/app/browser.rs | if let Some((mime, data)) = app.chip_picture(cell, ordinal) { | pictures draw natively in the scrollback, never through a browser page
cut: none crates/tui/src/cell.rs
cut: none crates/tui/src/markdown/run.rs
shares: #3145 the console tick one-liner sits beside other console changes in crates/console/src/lib.rs
shares: #3141 Cargo.toml, the chat test file, the console lib and design §18.3 carry concurrent work
shares: #3139 crates/console/src/lib.rs has other open edits in flight
shares: #3137 the chat tests, console lib and design table carry concurrent edits
shares: #3136 docs/YI_DESIGN.md has concurrent edits in other PRs
shares: #3125 the chat tests file has another open PR editing it
shares: #3122 design §18.3 is edited concurrently
shares: #3117 docs/YI_DESIGN.md is edited concurrently
---

A tool result's picture in the console transcript is drawn by the terminal from its own PNG bytes or a box-shrunk RGBA re-encode, through kitty Unicode placeholders. The Chrome/Moli page that used to be opened over the twelve rail rows is gone from this path, so its white page background is gone too and a transparent pixel shows the terminal's ground. Terminals without kitty keep the rails, and the view chip still opens the picture in a browser pane on press. Non-PNG pictures (JPEG, GIF, WebP) keep the rails because no decoder for them is in the dependency table. A picture pane opened as its own pixels now fits its image inside the pane's width and height at the image's own aspect ratio, centred, and refits on resize.
