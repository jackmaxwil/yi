---
issue: Refs #3224
growth: +2359 four things the Mac app does with a chat had no way in the console; weighed for deletion: the composer's marks, the palette, the review's drawing and `_yi/read` are reused, no verb is added, and what stays is the line cursor, the places list, the three lists' readers and one pane that draws them all
decision: the console shows a chat's findings, its last turn's trace and its logs as three lists in one pane, a row opening in place, with no bars or charts, and a turn is timed from the entries the session stored instead of from when frames arrived | the owner: "TUI, IOS, and Desktop need full parity."; stored times read the same after a resume, where the desktop's own clock starts over, and one pane costs one key where three would cost three | delete `records.rs`, its three readers and `app/records.rs`; nothing on the wire or on disk names them
raise: comments +117
raise: crate console +2219
raise: crate tui +141
raise: tests +601
ledger=: console review comments | 17.4 | core | M | S | ↵ or a press on a line's number in the console's Review comments on that line; each comment is drawn under its line and waits in the chat's draft as one mark, and the next prompt carries its place, its words and the line
ledger=: console new chat elsewhere | 17.4 | core | M | S | ⌥⇧N or `in <path>` in the palette starts a chat in one of the project's checkouts as it is, in a known project, or in any folder of the daemon's machine; the folder list names what the host's cap left out
ledger=: console attached chats | 17.4 | core | M | S | ⌥⇧A (palette `attach <name>`) or a session's menu sets another chat in the draft as one mark, and the prompt carries its title and `history://` address; a draft holds twelve attached things of at most 8 KiB each, and a cut names what was kept
ledger=: console lists pane | 17.4 | core | L | M | ⌥⇧F shows a chat's findings, its last turn's timed steps, and its logs (40 calls, 20 lines each, then the worker's log over `_yi/read`), each row opening in place and attaching to the prompt with `a`; every cut names what was kept and its cap
cut: none crates/console/src/app/port.rs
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

⌥⇧F opens a pane of lists beside a chat: what is left to check, the steps of the last turn with how
long each took and what it cost, and what ran and what the worker logged. A row opens in place, and
`a` puts it on the prompt. The status row now also shows a goal's token budget, which it never could:
the console read the fields under names the daemon does not send.
