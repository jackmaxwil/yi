---
issue: Closes #2840
---
New chat on a phone keeps the host's folders. A link can now say its server is on another machine
(`Link::far`, stored once at connect as `Wire::far`), and while it does, New chat stops treating
a folder that is not a directory here as gone.

- On a far link the project menu keeps every known and listed folder, the saved projects setting
  is never rewritten for a missing folder, and New chat never falls back to this machine's home.
- `session/new` on a far link sends the chosen folder as `cwd`, which the daemon routes on today,
  and as `_meta.yi.workspace`, which no daemon reads yet.
- The folders come from the saved projects and the host's `session/list`; `_yi/workspaces` is not
  on main, so it is not asked for.
- The phone's "New" row now opens New chat, in the row's project, under the "Threads" way back;
  before, it asked for New chat while the window already showed the list in its place.
- A local link, the Mac app's, is unchanged: `UnixLink` reports local unless the phone marks its
  link with `apart()`.
