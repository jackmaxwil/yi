---
version: 0.1572.0
issue: Refs #1719
raise: crate acp +373, tests +249, comments +12
growth: +372 the hidden-row rule and its in-file tests; weighed hiding in the console (other clients would still show the rows) and the delayed write, which lost conversations
---

The daemon's session list now leaves out a blank conversation: nobody attached, no message, name, pin, schedule, heartbeat, goal, plan or unread input, and no shell, cell or host call since the daemon started. This empties the console's sidebar of blank rows from other folders, from the console's next start; blank conversations of the console's own folder are still listed, as is any listing by folder and `yi sessions list`. Hiding is all it does: the file and the stored row stay, and the session opens by id. Any read that fails keeps the row.

The idea and the first implementation are Maximillian Ludwick's. That version delayed writing the file until the first prompt; the delay was dropped because it lost conversations that were unloaded, replaced or started some other way.
