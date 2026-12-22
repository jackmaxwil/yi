---
issue: Refs #3155
raise: crate tui +686, crate runtime +77, crate types +134, tests +412, comments +42, over-cap +3
growth: +884 full-path presenter, OSC 8 links and the surface sweep; deleted the global identity map, the old-line wrappers, the dead warning and the scan test's shared temp file
cut: none crates/tui/src/cell.rs
cut: none crates/tui/src/render.rs
cut: none crates/tui/src/transcript.rs
cut: none crates/tui/tests/cards.rs
cut: none crates/tui/tests/diffview.rs
cut: none crates/tui/tests/pycell.rs
cut: none crates/tui/tests/toolcells.rs
cut: none crates/tui/tests/tui_unit.rs
cut: none desktop/crates/panes/src/chat/tools.rs
shares: #3152 shares crates/tui/src/app.rs, app/commit.rs, cell.rs, history.rs, lib.rs and tests/run_chip.rs; this branch edits the same TUI cwd/lines plumbing only
shares: #3150 shares crates/runtime/src/tools.rs; this branch adds Location attachment beside the existing tool flow
shares: #3141 shares crates/console/src/sidebar.rs, crates/runtime/src/tools.rs, crates/tui/tests/tui_e2e.rs and tests/waits.rs; path display edits touch the same files
shares: #3140 shares crates/console/src/sidebar.rs; path display fix only
shares: #3139 shares crates/console/src/sidebar.rs; path display fix only
shares: #3137 shares crates/tui/tests/tui_e2e.rs and tests/waits.rs; test call sites updated for the new cwd argument
shares: #3136 shares crates/runtime/src/tools.rs; Location attachment only
shares: #3127 shares crates/tui/src/port.rs; path summary signature change only
shares: #3125 shares crates/tui/src/port.rs and desktop/crates/panes/src/chat/composer.rs; path display edits only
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
- Narrow labels (status bar, child rows, tree picker, console labels, Desktop tabs, chips, checkout names and
  settings rows) and the Files pane rows keep their short form rather than clip a
  full path.
- Verification uses a unique long-path fixture, presence plus correctness plus
  decoded-target checks, and asserts file contents after a click.

## Implementation

- `yi-types` `path`: `absolute(raw, cwd)` and `file_uri(path)` are the one
  presenter every surface uses.
- TUI tool cards (read, write, edit targets, patch headers) and tree summaries
  render the resolved absolute path. The status bar and child rows keep their
  short text, and their link carries the whole path.
- Desktop, console and the OSC 8 terminal link carry the same absolute path.

## Limits

- Non-UTF-8 paths are shown with lossy replacement and are not linked; there is
  no keyboard or reveal fallback.
- Paths the worker did not touch fall back to a lexical join that keeps `..`
  for the OS; the worker's own resolution is the canonical spelling.
- `Location` carries only the path and the file identity; there is no host
  field and no remote-host link.
