---
version: 0.1546.0
decisions: D904, D905
issue: #3119
ledger~: permission modes/rules/holds, deterministic auto | `--yolo` runs without prompts, outside any sandbox, with the network open, and only the catastrophic denylist refuses; a credential store is denied in every mode; Auto never asks a person: proven-safe commands run, anything unproven runs contained automatically with no classifier needed, an explicitly enabled classifier may approve or deny a contained run, and a real refusal carries agent recovery | `--yolo` runs without prompts, outside any sandbox, with the network open, and only configured deny rules refuse, with desktop and browser commands, writes outside project scope and a non-blocking `ask_user`; Auto never asks a person and uses no classifier: reads and workspace writes run, other commands run contained or directly when no sandbox exists, public network destinations run, desktop and browser commands are allowed and session rules, walls and confirmations do not block; Ask keeps configured scope, exact session allows, configured allow/ask and read-only rules, with credential-store, alias and catastrophic guards restored for Ask and Auto (yolo stays configured-deny-only), holds honored in Ask, and auto walls, scope and contained allowed calls kept; gate JSON and `/permissions` report the mode policy and build image; handoff stays available in every mode
ledger~: permission modes/rules/holds, deterministic auto | and three consecutive refusals force the final answer | and the consecutive-refusal circuit breaker is disabled
ledger=: reload tool | 7 | core | H | M | one `reload` model tool asks the daemon to replace this project's worker with the installed `yi` binary (or upgrade the whole server when no install receipt names one), returns waiting blockers immediately and resumes the session from the ledger when the turn is idle (`reload::tests::reload_queues_waiting_and_reports_result`, T0); covered by `skills/yi/reload/SKILL.md`
raise: crate runtime +199
raise: crate tools +5
decision: Auto confirmations resolve AllowOnce by policy without a classifier or person | auto is unattended and the owner asked for confirmations to stop rejecting by default | restore classifier or person gating in confirm_judged
decision: Auto public network runs through the OS profile plus command-level non-public token refusal | the owner asked public network commands to run automatically and no transparent proxy exists for direct connections | set NetworkPolicy::Public to Off or require the egress proxy
cut: none .config/nextest.toml
cut: none crates/permission/src/catastrophic.rs
cut: none crates/permission/src/decide.rs
cut: none crates/permission/src/desktop.rs
cut: none crates/permission/src/lib.rs
cut: none crates/permission/src/rules.rs
cut: none crates/permission/src/safety.rs
cut: none crates/permission/tests/decide.rs
cut: none crates/permission/tests/integration.rs
cut: none crates/permission/tests/scope.rs
cut: none crates/runtime/src/ask_user.rs
cut: none crates/runtime/src/gate.rs
cut: none crates/runtime/src/goal/mod.rs
cut: none crates/runtime/src/handoff.rs
cut: none crates/runtime/src/kernel.rs
cut: none crates/runtime/src/lib.rs
cut: none crates/runtime/src/permission.rs
cut: none crates/runtime/src/permission/auto.rs
cut: none crates/runtime/src/permission/egress.rs
cut: none crates/runtime/src/permission/forge.rs
cut: none crates/runtime/src/permission/kept.rs
cut: none crates/runtime/src/permission/late.rs
cut: none crates/runtime/src/session/run.rs
cut: none crates/runtime/src/slash.rs
cut: none crates/runtime/src/tools.rs
cut: none crates/runtime/src/wiring.rs
cut: none crates/runtime/tests/classifier_e2e.rs
cut: none crates/runtime/tests/gate_battery.rs
cut: none crates/runtime/tests/permission_auto.rs
cut: none crates/runtime/tests/permission_scope.rs
cut: none crates/runtime/tests/recursion_e2e.rs
cut: none crates/runtime/tests/sandbox_seam.rs
cut: none crates/tools/src/sandbox.rs
cut: none crates/tools/src/sandbox/browser.rs
cut: none crates/tools/tests/contain.rs
cut: none crates/tools/tests/sandbox.rs
---
Permission modes were reduced to one small rule set per mode: yolo refuses only by configured deny rules and never asks, auto runs contained or directly without a classifier or person gate, and ask keeps configured scope, exact session allows, configured allow/ask and read-only. Desktop/browser refusal, the credential-store belt, alias and catastrophic command checks, holds, scoped session grants, the classifier confirmation and egress gates, wall/host duplicate gates for yolo and auto, and the refusal circuit breaker are cut from permission decisions. Policy and build image are now reported in gate JSON and `/permissions`. A `reload` model tool asks the running daemon to replace this project's worker with the installed binary (or upgrade the whole server), returning immediately with waiting blockers and resuming the session on the new build once the turn is idle.
