---
issue: Closes #3328
raise: tests +1
decision: Off the forge, `just check` runs what the branch's changes can turn red, and the forge runs everything: done is a green local check, then a green forge | One check was two CPU-hours from cold, most of it work the change could not reach and the forge does again; four at once put this Mac at load 300 | `GATE_ALL=1 just check`, or return True from `local_scope.everything`
---

**A check costs a fraction of what it did.**
