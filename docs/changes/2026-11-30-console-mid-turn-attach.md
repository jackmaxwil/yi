---
issue: Closes #2488
raise: tests +79, crate console +8, crate types +3, crate acp +2
---
A console pane opened on a session whose turn was already running now steers and cancels that turn. The pane's running flag was set only by a live `AgentStart`, which a pane attached mid-turn never saw, so Esc sent nothing and Enter sent `session/prompt`, which the worker held as a follow-up until the turn ended; a turn polling CI in ten-minute bash waits looked frozen for as long as it ran. `session/resume` now answers `_meta.yi.running: true` while a run is in flight (absent when idle), and the console starts the turn on every chat bound to the session that is not already running.
