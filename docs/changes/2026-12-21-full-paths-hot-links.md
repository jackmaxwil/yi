---
issue: Refs #3155
raise: crate tui +508, crate runtime +77, crate types +134, tests +200, comments +29, over-cap +3
growth: +705 full-path presenter, OSC 8 links and the surface sweep; deleted the global identity map, the old-line wrappers, the dead warning and the scan test's shared temp file
cut: none crates/tui/src/cell.rs
cut: none crates/tui/src/render.rs
cut: none crates/tui/src/transcript.rs
cut: none crates/tui/tests/cards.rs
cut: none crates/tui/tests/diffview.rs
cut: none crates/tui/tests/pycell.rs
cut: none crates/tui/tests/toolcells.rs
cut: none crates/tui/tests/tui_unit.rs
cut: none desktop/crates/panes/src/chat/tools.rs
cut: none desktop/crates/panes/src/files/pane.rs
---
Show every user-visible path as the complete absolute path and make it a
clickable link. Settled plan folded from the ideation write-up and the
critique of it.

## Requirements

- R1: every place the product shows a file or folder to the user shows the
  complete absolute path, never shortened, relative, name-only or elided.
- R2: that displayed full path is a clickable hot link that opens the file or
  folder it names.

## What the critique changed

- Resolution moves to the source (the worker attaches an absolute location)
  after the critique showed the client has no per-event working folder.
- Opening uses the displayed absolute location, not a repo-relative address,
  after the critique showed the two could differ.
- The console is a terminal app with hit regions and `show_file`, not a browser
  page; joined consoles show the full path with no link.
- Lexical `..` collapse was dropped in favour of the OS-verified path the tool
  touched, and `Place` was renamed `Location` to avoid the existing kind.
- Tabs become a wrapping list of full paths, tree rows become wrapped rows, and
  model prose links resolved paths at render time.
- Verification uses a unique long-path fixture, presence plus correctness plus
  decoded-target checks, and asserts file contents after a click.

## Implementation

- `yi-types` `path`: `absolute(raw, cwd)` and `file_uri(path)` are the one
  presenter every surface uses.
- TUI tool cards (read, write, edit targets, patch headers), tree summaries and
  the status bar cwd render the resolved absolute path; the status bar drops
  the place segment whole instead of shortening it.
- Desktop, console and the OSC 8 terminal link carry the same absolute path.

## Limits

- Non-UTF-8 paths are shown with lossy replacement and are not linked; there is
  no keyboard or reveal fallback.
- Paths the worker did not touch fall back to a lexical join that keeps `..`
  for the OS; the worker's own resolution is the canonical spelling.
- `Location` carries only the path and the file identity; there is no host
  field and no remote-host link.
