---
version: 0.1460.0
issue: Refs #2948
raise: crate cli +13, crate console +5, tests +1
growth: +18 the started-mode field, its check and the applied-session set; weighed sending the mode on every resume, and kept a session's later change
---

A console run that started with an explicit mode — `--yolo`, `--auto`, `--confirm`, or `permissions.mode` in the config — now applies that mode to every session it opens or resumes, once per session. A mode the user changes inside the session afterwards sticks until the next run. A run that names no mode leaves each session on its own saved mode.
