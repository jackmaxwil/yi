---
version: 0.1621.0
decisions: D946, D947
issue: Refs #3224
growth: +3494 four things the Mac app does with a chat had no way in the console; weighed for deletion: the composer's marks, the palette, the review's drawing and `_yi/read` are reused, no verb is added, and what stays is the line cursor, the places list, the three lists' readers and one pane that draws them all
decision: the console shows a chat's findings, its last turn's trace and its logs as three lists in one pane, a row opening in place, with no bars or charts, and a turn is timed from the entries the session stored instead of from when frames arrived | the owner: "TUI, IOS, and Desktop need full parity."; stored times read the same after a resume, where the desktop's own clock starts over, and one pane costs one key where three would cost three | delete `records.rs`, its three readers and `app/records.rs`; nothing on the wire or on disk names them
decision: a console whose window is not in front has its terminal say a question, a failed turn, a finished turn and an approval in the chat that is open, once each holds for a second; a finish is said only for the turns the chime plays for and `console.sound: false` silences both | the owner: "TUI, IOS, and Desktop need full parity."; the Mac app says all four while no window of its is in front, and the console could not tell whether it was; this amends D918, which kept notices to approvals in other chats | drop `app/notices.rs`'s news and the focus report, and approvals in other chats are said as before
raise: comments +168
raise: crate console +3160
raise: crate runtime +1
raise: crate tui +333
raise: tests +1790
ledger=: console review comments | 17.4 | core | M | S | ↵ or a press on a line's number in the console's Review comments on that line; each comment is drawn under its line and waits in the chat's draft as one mark, and the next prompt carries its place, its words and the line as it read when the comment was opened
ledger=: console new chat elsewhere | 17.4 | core | M | S | ⌥⇧N or `in <path>` in the palette starts a chat in one of the project's checkouts as it stands, no chat's own lane among them, in a known project, or in any folder of the daemon's machine; the folder list names what the host's cap left out
ledger=: console attached chats | 17.4 | core | M | S | ⌥⇧A (palette `attach <name>`) or a session's menu sets another chat in the draft as one mark, and the prompt carries its title and `history://` address; a draft holds twelve attached things of at most 8 KiB each, and a cut names what was kept
ledger=: console lists pane | 17.4 | core | L | M | ⌥⇧F shows a chat's findings, its last turn's timed steps, and its logs (40 calls, 20 lines each, then the worker's log over `_yi/read`), each row opening in place and attaching to the prompt with `a`; every cut names what was kept and its cap
cut: none crates/console/src/app/port.rs
ledger=: console background notices | 17.4 | core | M | S | while the terminal reports the console's window is not in front, a question, a failed turn, a finished turn and an approval each reach the user through OSC 9 or OSC 99 with their first line after holding for a second, 1.1 s apart when several are due, a question or approval first and none that was answered meanwhile; in front nothing new is said, and `console.sound: false` silences the finished one
cut: none crates/console/src/app.rs
cut: none crates/console/src/notify.rs
cut: none crates/console/src/panes.rs
cut: none crates/tui/src/composer.rs
shares: #3271 the debugger adds its own pane, keys (⌥d, F5 to F11), request and paste beside ours, on none of our keys; it lands first and this branch keeps both
shares: #3272 it changes how a sidebar default is saved and how a restart is waited for; this branch adds two requests beside them; it lands first and both stay
shares: #3270 one setting beside the sentence of `console.sound` and its line in the generated reference, and another test of the console
shares: #3141 language help adds its own rows and settings to the console; both sides are kept when the second lands
shares: #3219 one help sentence of `console.sound` and its line in the generated reference
shares: #3268 its design lines are in other sections
shares: #3267 its design lines are in other sections
shares: #3266 its design lines are in other sections
shares: #3265 its design lines are in other sections
shares: #3262 its design lines are in other sections
shares: #3261 its design lines are in other sections
---

The console shows a session's changed lines, but to answer one you had to describe the place by hand.
In the Review pane, Enter now puts a cursor on the marked file's first changed line, the arrows move
it, and Enter again opens a comment under that line; a press on a line's number does the same. The
comment is drawn under its line and waits in the chat's draft as one mark, `[lib.rs:2 #1]`, which
any delete that touches it takes out whole, as it now does for a long paste's mark. The next prompt
carries the place, the words and the line as it read when the comment was opened, though an edit has
moved or changed it since. Words in the box stay until Enter or Esc, and `l` pressed before a comment
no longer counts as the first of the two that land. The first `B` of the two that stop bringing main in
is forgotten the same way, by a paste or a click as by another key.

⌥⇧N, or `in <path>` typed in the palette, starts a chat somewhere else: in one of the project's
worktrees as it stands, on its branch and in no lane of its own (another chat's lane is not listed); in a project the sidebar knows; or in
a folder walked to from home. The folders come from the machine the sessions run on.

A file and a picture could already be put on a prompt; another chat could not. ⌥⇧A picks one in the
palette, and a session's right-click menu has it too. The prompt gets the chat's name and its address,
so the agent reads that chat as it stands.

⌥⇧F opens a pane of lists beside a chat: what is left to check, the steps of the last turn with how
long each took and what it cost, and what ran and what the worker logged. A row opens in place, and
`a` puts it on the prompt. An open list costs nothing while its chat rests, and beside a running
turn each step is read once, as it comes. The status row now also shows a goal's token budget, which
it never could: the console read the fields under names the daemon does not send.

While the console's window is in the background, the terminal's own notice now says when a chat asks
you something, needs an approval, failed, or finished a turn you sent, each with the first line of its words. When
several are due they go out one after another, what waits for you first, and a question answered
meanwhile is not said. The chime's setting covers the finished one, so there is one switch and not two. It needs a
terminal that reports focus; in one that does not, only approvals in other chats are said, as before.
