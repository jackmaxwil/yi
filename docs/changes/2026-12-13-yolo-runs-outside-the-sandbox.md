---
raise: tests +30, crate runtime +30
growth: +30 the mode-aware containment check and its test; weighed leaving the sandbox decision to the permission mode and keeping it in the gate
---

Yolo runs a command that leaves the sandbox outside it. The broker already knows yolo is uncontained; the allowed path now asks that predicate instead of whether a sandbox exists, so a compound that needs the network or a credential store is not refused for a containment the session does not use. The wall, a configured deny, the catastrophic denylist and a session's own rules still decide first.
