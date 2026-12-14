---
version: 0.1483.0
issue: Closes #2830
shares: #2856 both add a paragraph to desktop/docs/architecture.md, in different sections; whichever lands second merges main
shares: #2854 this branch stands on #2858, which adds `Tokens::touch` to desktop/crates/core/src/tokens.rs; #2854 changes one colour there
---
Yi Desktop gains a view for a window too narrow for its grid, `yd_panes::compact::view`: a top row
(back, the session's name, its state), the one pane the window is filled with, and a bottom bar of
Chat, two slots and All, inside the safe area and above the keyboard. The two slots hold the panels
a session used last; a panel keeps its slot and a third takes the slot used longest ago, in place.
All lists every kind of panel by its own name: a kind with something to show is a tile with the line
its pane's bar already says ("2 files · +54 −1"), the rest sit under "Nothing to show yet", and the
kinds a client with no source of its own cannot have yet are grouped under the reason. Back from a
child agent's conversation is its parent's chat, and from anywhere else the thread list; a swipe in
from an edge goes to the bar's next panel. The grid model is unchanged: a narrow window is one whose
poll keeps it filled with the pane that has the keys, so every press that already opened a pane on
the Mac opens it here.

A phone's tokens are `yd_ui::theme::scale::phone`: the touch sizes, with the view zoomed by the body
size over the Mac's 11.5, so every pane's text is 16 points on the glass without a font being
changed, and a new `space.hit` token of 44 points that buttons, Chat's turn and step rows, its
agents' rows and its composer read. A Mac's theme has no `space.hit` and draws as before. The thread
list's tree lines now meet at any row height. Six scenes draw the view at 390 by 844, and the
44-point test holds over all of them.

The grid now counts a filled window's fill as its only drawn pane, and a pane that arrives by
itself while a window is filled arrives unseen. So a pane behind a fill keeps its dot until it is in
front, on the Mac as on a phone; before, any pane docked in front of its stack lost its dot though
the fill hid it. The scene pool grows from 256 to 320 slots.
