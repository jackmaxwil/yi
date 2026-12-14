---
version: 0.1530.0
issue: Closes #2997
raise: tests +31, comments +6, crate runtime +32, crate acp +28
shares: #2980 its host-browser methods and this branch's resume wait are separate lines in the worker's request loop and separate tests
shares: #2981 stacked on #2980, the same separate lines in the request loop and the tests
---
A `session/resume` sent on a turn's idle frame could replay the session without that turn's end checkpoint, because the checkpoint's git capture and its entry are written after the session goes idle; a second resume moments later then replayed one entry more, which failed `acp_protocol::a_resume_after_an_entry_replays_what_follows_it_and_refuses_an_unknown_one` on both CI tries. A `session/close` or an idle eviction in the same window retired the store, so the end checkpoint was refused and lost. A session is now settling from its run's end until the end checkpoint is stored. Before a worker answers a `session/resume`, `session/close` or `session/new`, a request that loads an unloaded session (which may unload another), a `/reload` or a worker replacement, it waits for every settling session to finish (bounded at 30 s, so a hung git capture cannot hold the worker); the timed idle eviction never picks a settling session. A prompt to a loaded session never waits. The git capture stays off the answer's path: the idle frame is not delayed. The end capture also waits for a per-call snapshot still running, so no tree snapshot lands after the turn's end.
