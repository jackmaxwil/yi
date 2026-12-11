---
version: 0.1423.0
issue: Closes #2840
raise: comments +2
raise: tests +21
raise: crate acp +39
---
New chat on a phone keeps the host's folders. While the link says its server is another machine
(`Wire::far`, set once at connect from `Link::far`, from #2836), New chat stops treating a folder
that is not a directory here as gone.

- On a far link the project menu keeps every known and listed folder, the saved projects setting
  is never rewritten for a missing folder, and New chat falls back neither to this machine's home
  nor to the folder the app was launched in.
- A fresh phone knows no folder, so New chat shows a field, "Folder on <host>", where one is
  typed; the menu's last row, "Another folder on <host>…", brings it back beside the chip. The
  phone's own Files chooser is not offered for a host's folders. The phone now declares the
  saved-projects setting and keeps it in a file of its own, so a folder used once is offered again.
- Send with no folder says "Pick a folder on <host> first" under the box instead of doing
  nothing, and a refused `session/new` shows the host's own words there, on the Mac too.
- A daemon refuses `session/new` for a `cwd` that is not a directory on its host, naming the
  folder, for every client: it used to spawn a worker and run a turn in nothing.
- The folders come from the saved projects and the host's `session/list`; `_yi/workspaces` is not
  on main, so it is not asked for.
- The phone's "New" row opens New chat, in the row's project, under the "Threads" way back, and
  `/new` in a conversation opens it too; before, a fresh window drew the list for both.
- A local link, the Mac app's, is unchanged: only a link that names a host is far.
