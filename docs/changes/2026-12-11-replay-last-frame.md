---
version: 0.1459.0
issue: Refs #2948
raise: crate console +67, tests +78, comments +11
growth: +74 the replay frame's last marker, its decode, chunks kept per session and child and dropped on a resume, and three regressions; weighed inferring the final frame from leafId, and kept the final frame byte-identical for older clients
---

The daemon computed a replay frame's `last` flag but never put it on the wire, so a console treated every chunk as the final one and repainted the resume from the top. A streaming frame now carries `last: false`; the final frame omits it, which older clients already read as final.
