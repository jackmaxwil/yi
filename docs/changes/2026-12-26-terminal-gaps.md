---
issue: Refs #3224
growth: +875 the console reviewed a change but could not answer it; weighed for deletion: nothing it does today covers a comment on a line, so the drawing, the draft and the chat's composer are reused and only the cursor, the mark and the words are new
raise: comments +65
raise: crate console +806
raise: crate tui +141
raise: tests +314
ledger=: console review comments | 17.4 | core | M | S | ↵ or a press on a line's number in the console's Review comments on that line; each comment is drawn under its line and waits in the chat's draft as one mark, and the next prompt carries its place, its words and the line
ledger=: console new chat elsewhere | 17.4 | core | M | S | ⌥⇧N or `in <path>` in the palette starts a chat in one of the project's checkouts as it is, in a known project, or in any folder of the daemon's machine; the folder list names what the host's cap left out
ledger=: console attached chats | 17.4 | core | M | S | ⌥⇧A (palette `attach <name>`) or a session's menu sets another chat in the draft as one mark, and the prompt carries its title and `history://` address; a draft holds twelve attached things of at most 8 KiB each, and a cut names what was kept
---

The console shows a session's changed lines, but to answer one you had to describe the place by hand.
In the Review pane, Enter now puts a cursor on the marked file's first changed line, the arrows move
it, and Enter again opens a comment under that line; a press on a line's number does the same. The
comment is drawn under its line and waits in the chat's draft as one mark, `[lib.rs:2 #1]`, which
backspace takes out whole. The next prompt carries the place, the words and the line itself.

⌥⇧N, or `in <path>` typed in the palette, starts a chat somewhere else: in one of the project's
worktrees as it stands, on its branch and in no lane of its own; in a project the sidebar knows; or in
a folder walked to from home. The folders come from the machine the sessions run on.

A file and a picture could already be put on a prompt; another chat could not. ⌥⇧A picks one in the
palette, and a session's right-click menu has it too. The prompt gets the chat's name and its address,
so the agent reads that chat as it stands.
