---
version: 0.1461.0
decisions: D876
issue: Refs #2948
decision: `Yolo` skips configured ask rules and holds but still meets every deny and the credential-store gate, which asks for a key read through a second name and refuses a cd chain past its cap (§8 order: configured allow/ask, credential-store deny/ask, hold, mode) | "yolo never asks" is for prompts a person configured; an early yolo allow placed before the credential-store gate let `cat key-copy` read a hard-linked ~/.ssh key and skipped a deny meant for every mode | return `Allow` for yolo after session rules, before configured allow/ask
raise: crate permission +3, tests +50
growth: +2 yolo's skip of configured asks and holds and its precedence line; weighed an early yolo return, which skipped the credential-store gate, and kept every deny
cut: none crates/permission/src/decide.rs
---

Yolo mode now skips a configured ask rule and a hold, so it does not interrupt for either. A credential-store read still asks and a cd chain past the check's cap is still refused. The catastrophic denylist, write scope, a configured deny and a session's own rules still decide first. `permissions.mode` already defaulted a run to yolo; the gate was what still asked.
