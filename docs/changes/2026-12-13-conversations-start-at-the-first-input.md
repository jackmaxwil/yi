---
raise: crate acp +22, crate runtime +147, crate session +85, tests +103, comments +22
growth: +383 the deferred session store, the sweep that forgets a session with no message, and the test that closes the door on both; weighed folding the pending lines into the header write and keeping the sweep in the CLI, and the store owns them because a session without a file must still hold its own lines
---

A conversation now begins at its first input. `session/new` keeps the session's lines in memory, so a window opened and left alone writes nothing: no file, no row in the list, nothing to clean up. The first prompt attaches the file under the id the pane already holds, publishing the header and everything held beside it in one atomic write, so a reader never sees a partial file.

`session/close` drops a session that never took a line, with the boards made beside it, and the hourly sweep and `yi gc` forget any session file with no message an hour old, so the blank conversations older builds left cannot come back.

Deleting a session's boards moved out of the CLI into `yi_runtime::session_files`, which the close path and the sweep share.
