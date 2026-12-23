---
version: 0.1579.0
issue: Refs #3155
raise: crate tui +300, tests +552, comments +24
growth: +300 one module for the path text and its link; dropped the screen scanner, the alias table, the copied diff, the stored location and every Desktop and console change
---
A read, edit or write tool card shows the whole path of the file it names, and
in the terminal that path opens that file.

- The path is built from the call's target, joined to the session's folder, with
  `~` expanded. An address with a scheme, such as `yi://`, stays as written.
- A folded row too narrow for the path cuts it at the front, so the file name
  stays; an expanded card wraps it whole. A grouped row of reads holds what the
  names as called hold, shows a whole path only in the room they leave, and
  counts the rest in `+N`. The link is the whole path either way.
- The link is carried by the span where the path is drawn. Nothing scans screen
  text, so paths in prose, search results and diffs are unchanged.
- No link over SSH, to a file that is not there, to a directory, to an
  executable, or to a file the system acts on when opened, such as `.terminal`
  or `.dmg`. That is judged when the card is drawn: a file made executable
  later keeps the link already in scrollback.
- A worker's cards are left as written and unlinked: its folder is not known.
- The console has no links. Its live cards show the whole path; cards it replays
  show the path as called, because a chat's checkout is not known yet.
- A resumed terminal session builds its paths from the folder it now runs in,
  so after that folder moves an old card names the file there.
- Session files are unchanged.
