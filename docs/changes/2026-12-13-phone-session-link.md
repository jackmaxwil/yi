---
version: 0.1506.0
decisions: D892
issue: Closes #2970
shares: #2971 chat/pane.rs and its scenes come from #2867, the base this branch stands on through #2968; this branch does not edit them
decision: a narrow window's top row names the session for every panel of a kind a session owns (the kinds `PaneKind::wide` says are not about the Mac or the app), lists the five sessions worked in last on a press, and the panel drawn follows the one picked; back from a panel is the session's chat | the owner, 2026-12-13: "Some things are tied to specific sessions. For example, ipython is. There should be some session navigation and sticky session linking"; a Mac already scopes those kinds to the session a window shows, so the phone uses the same rule | revert compact.rs's `switcher` and `sessioned`
---
A phone's panels follow the session the person is in, and say which.

- The top row of a narrow window names the session over every panel a session owns: IPython,
  Changes, Terminal, Files, Logs, Trace, Agents and the rest of the kinds a Mac scopes to the
  session a window shows (`PaneKind::wide` is false). A press on the name lists the five
  sessions worked in last and a row for all of them; picking one shows it in place, and the
  panel drawn follows it: IPython shows the new session's kernel, Terminal its shells. The grid
  is told of the session before the panel is opened, so the old session's panel, still docked
  for a moment, is not the one that comes up.
- A panel about the Mac or the app (Settings, Themes, Containers, Hosts, VMs, Daemons,
  Plugins, Language servers, Assets) names itself in the top row, offers no session, and stays
  as it was when the session changes.
- Back from a panel is the session's chat, as it already was from a child agent's
  conversation; back from the chat or All is the session list.
- A bar slot or an All tile opens its panel for the session shown, never the one it was first
  opened in. This already held, since every panel reads the window's session; a test now pins
  it both ways.
- In a narrow window an IPython cell's `In` and `Out` sit over its code and outputs, which take
  the whole width, where a 38-point column beside them pushed the code 66 points in. Code,
  outputs and errors break a word longer than a line inside itself: a quoted path or a digest
  ran off the right edge, as the owner's path to the grid view did.
