---
raise: crate acp +2, crate console +2, crate types +3, tests +22
growth: +9 the replay frame's last marker, its decode and two regressions; weighed inferring the final frame from leafId, and kept the final frame byte-identical for older clients
---

The daemon computed a replay frame's `last` flag but never put it on the wire, so a console treated every chunk as the final one and repainted the resume from the top. A streaming frame now carries `last: false`; the final frame omits it, which older clients already read as final.
