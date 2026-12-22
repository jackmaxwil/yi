---
issue: Refs #3155
raise: crate tui +266, tests +308, comments +19
growth: +266 one module for the path text and its link; dropped the screen scanner, the alias table, the copied diff, the stored location and every Desktop and console change
---
A read, edit or write tool card shows the whole path of the file it names, and
in the terminal that path opens that file.

- The path is built from the call's target, joined to the session's folder, with
  `~` expanded. An address with a scheme, such as `yi://`, stays as written.
- A row too narrow for the path cuts it at the front, or in a grouped row of
  reads keeps the name as called, so the file name stays. The link is the whole
  path either way.
- The link is carried by the span where the path is drawn. Nothing scans screen
  text, so paths in prose, search results and diffs are unchanged.
- No link over SSH, to a file that is not there, to a directory, to an
  executable, or to a file the system runs on open such as `.terminal`.
- A worker's cards are left as written and unlinked: its folder is not known.
- The console shows the whole path and has no links.
- Session files are unchanged.
