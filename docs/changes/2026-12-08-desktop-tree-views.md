---
version: 0.1379.0
issue: Refs #2616
ledger+: desktop app | `/tree`, or Esc twice in an empty composer with no turn running, opens the session tree over the composer: every stored entry, branches a rewind left included, a fork's branches one step in, the leaf's branch dotted, with the terminal's keys (↑↓, ⌥↑↓ by turn, PgUp/PgDn, Home/End, Tab for the filter, typing to search, Esc to close) and a `[…] rows a–b of n` line when it shows a window of a longer tree (`chat::pane::tests::tree`, `reduce::step::tests::tree`, the `chat/tree` scene, T0); `/plantree` asks `_yi/plan` and draws the ledger as the terminal's plan tree does (the summary line, the plan's head, a todo a row with its mark, what holds it or who runs it, its `after` edges, children and owned subplans), or the server's refusal when no plan is open; `/editor` opens the draft in the user's editor in a Terminal tab as Ctrl-G does, or says it could not where the app has no folder to write the draft to, rather than going to Yi (`shell::view::tests::editor::slash_editor_opens_an_editor_tab_as_ctrl_g_does`) (`chat::pane::tests::tree::plantree_reads_the_ledger_and_draws_each_todo_with_its_edges`, `chat::pane::tests::tree::plantree_on_a_thread_with_no_plan_says_the_servers_words`, the `chat/plantree` scene, T0)
---
Yi Desktop now has the terminal's session tree. Typing `/tree`, or pressing Esc twice in an empty
composer while no turn runs, opens a panel over the composer that lists every entry the server
stored for the thread, including the branch a rewind left behind.

- Rows read as the terminal's do: `user:` and `assistant:` lead the words, a fork's branches sit
  one step in under a connector, and a dot marks the branch the thread is on now.
- The keys are the terminal's: ↑↓ move, ⌥↑↓ jump a turn, PgUp/PgDn and Home/End, Tab steps the
  filter (said, user, all), typing searches, and Esc closes and gives the keyboard back to the
  composer. A press on a row picks it.
- Esc twice in a running turn still stops the turn, and a draft in the box keeps the tree shut.
  The first Esc in an empty box is now kept by the box rather than leaving it, so the second can
  reach it.
- Return on a row does nothing yet: rewinding to a picked entry is the open rewind work.
- `/plantree` opens the same panel over the plan ledger, read with `_yi/plan`: the terminal's
  summary line, the plan's head, then a row a todo with its mark (☐ pending, ◆ running, ☑ done,
  ✕ failed), who runs it or what holds it, its `after` edges, its children and the subplans it
  owns. Typing filters, Return or Esc closes. A thread with no open plan shows the server's own
  words for why. The Plan panel above the composer still counts the list; this is the ledger
  under it.
- `/editor` no longer goes to Yi and comes back as an unknown command: it opens the draft in the
  user's editor in a Terminal tab, as Ctrl-G does.
- Desktop reads the `leafId` its replay frames already carried, and keeps every stored entry's id,
  parent and one line of words for the tree.
