---
issue: Refs #2948
raise: crate permission +5, tests +24
growth: +6 the yolo early return and its precedence line; weighed deleting the hold branch's yolo case, and kept every catastrophic denial
---

Yolo mode now answers Allow before a configured ask rule, a credential-store path and a hold, so it never interrupts. The catastrophic denylist, write scope, a configured deny and a session's own rules still decide first. `permissions.mode` already defaulted a run to yolo; the gate was what still asked.
