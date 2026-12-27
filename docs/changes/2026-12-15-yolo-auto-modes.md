---
version: 0.1545.0
decisions: D901, D902, D903
raise: crate cli +3, crate permission +32, crate runtime +83, tests +219
decision: yolo runs unconfined with no prompts and an open network | the requested yolo contract: everything is run and network calls are allowed | revert the yolo branches in decide.rs, permission.rs, late.rs, egress.rs, kernel.rs and main.rs
decision: auto runs unproven commands contained without a classifier and never asks a person | truly automatic mode with containment replacing proof and no false-positive asks | revert auto.rs, safety.rs, catastrophic.rs and the confirmation gates
decision: auto egress allows any public domain with no classifier and no ask, while loopback, private, link-local, unique-local and .local/.internal/.localhost names are refused | the owner's ask counts network commands such as curl and ssh among mined false positives that must run, and a contained command that can reach only seeded hosts would keep failing on them | restrict the auto_public branch of egress_allowed in crates/runtime/src/permission/egress.rs to seeded and configured domains
ledger~: permission modes/rules/holds, deterministic auto | `--yolo` runs without prompts but inside the sandbox, refusing what the sandbox would have to ask about | `--yolo` runs without prompts, outside any sandbox, with the network open, and only the catastrophic denylist refuses
ledger~: permission modes/rules/holds, deterministic auto | Auto never asks a person: static allows run, an explicitly enabled classifier may approve uncertain calls contained, and every other refusal carries agent or operator recovery | Auto never asks a person: proven-safe commands run, anything unproven runs contained automatically with no classifier needed, an explicitly enabled classifier may approve or deny a contained run, and a real refusal carries agent recovery
cut: none crates/permission/src/safety.rs
cut: none crates/runtime/src/permission/auto.rs
cut: none crates/permission/src/catastrophic.rs
cut: none crates/runtime/tests/plan_ops.rs
cut: none crates/runtime/tests/classifier_e2e.rs
cut: none crates/runtime/tests/egress.rs
cut: none crates/permission/src/decide.rs
cut: none crates/permission/tests/decide.rs
cut: none crates/permission/tests/safety.rs
cut: none crates/runtime/src/gate.rs
cut: none crates/runtime/src/permission.rs
cut: none crates/runtime/src/permission/egress.rs
cut: none crates/runtime/tests/gate_battery.rs
---
Yolo mode no longer asks credential-store suspicion or confirmation questions and no longer attaches the Seatbelt sandbox to bash, kernel or subagent spawns. The mode fragment says the sandbox is off and the network is open. Auto mode runs unproven commands contained, keeps truly dangerous commands denied with agent remedies, never prompts a person, and fixes the credential-store and safety false positives mined from recent sessions.
